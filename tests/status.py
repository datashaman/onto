"""Freshness walkthrough, offline checks, publication and optional Explorer coverage."""
import errno
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone

from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
spec = (ROOT / "docs/specs/source-freshness.md").read_text()
yaml = spec.split("```yaml\n")[1].split("```")[0]
config = Path("ontology.yaml")
feed = Path("inventory.csv")
state = Path(".onto/status.json")
header = "sku,available,updated_at\n"


def status(*args, code=0, **settings):
    p = subprocess.run([binary, "status", "--json", *args], capture_output=True, text=True, timeout=15,
                       env={"PATH": os.environ["PATH"], "ONTO_DIR": str(Path.cwd()), **settings})
    assert p.returncode == code, (args, p.stdout, p.stderr)
    assert not any(x in p.stdout + p.stderr for x in ["A12", "secret", "panicked", "inventory.csv"])
    if code == 2:
        assert not p.stdout
        return
    report = json.loads(p.stdout)
    assert report["version"] == 1 and report["evaluated_at"].endswith("Z")
    return report["objects"]


def refresh(code=1):
    return status("--refresh", "--check", code=code)[0]


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    config.write_text(yaml)
    assert status("--check", code=1)[0]["monitor"] == "never_checked"
    assert not state.parent.exists()
    status("--check", "--check", code=2)
    for bad in ["0s", "1", "1h2m", "2.5h", "-3s", "1w", "99999999999999999999d"]:
        config.write_text(yaml.replace("2h", bad))
        status(code=2)
    for bad in [yaml.replace("updated_at: {}", "updated_at: {tags: [identifier]}"),
                yaml.replace("field: updated_at", "field: missing"),
                yaml.replace("actions: {}", "actions: {Fix: {on: inventory, set: [updated_at], purposes: [planning]}}")]:
        config.write_text(bad)
        status(code=2)
    config.write_text(yaml)
    feed.write_text(header+"A12,7,2020-01-01T00:00:00Z\n")
    assert refresh()["data"] == "stale"
    assert state.stat().st_mode & 0o777 == 0o600
    assert not Path(".onto/edits.sqlite").exists()
    assert "A12" not in state.read_text() and "inventory.csv" not in state.read_text()
    feed.unlink()
    assert status()[0]["data"] == "stale"
    assert refresh()["source"] == "unavailable"
    feed.write_text("sku,available\nA12,7\n")
    assert refresh()["source"] == "incompatible"
    feed.write_text(header+"A12,7,\nA12,8,\n")
    assert refresh()["source"] == "incompatible"
    now = datetime.now(timezone.utc).isoformat()
    for value in ["secret", "2021-01-01", "2024-05-06T12:00:00", "9999-01-01T00:00:00Z", "45000"]:
        feed.write_text(header+f"A12,7,{value}\nB,8,{now}\n")
        result = refresh()
        assert result["data"] == "unknown" and result["source"] == "reachable", result
    for rows in ["", "A12,7,\n"]:
        feed.write_text(header+rows)
        assert refresh()["reason"] == "no_timestamp"
    feed.write_text(header+f"A12,7,\nB,8,{now}\nC,0,2000-01-01T01:00:00+01:00\n")
    assert refresh(0)["data"] == "fresh"
    original = state.read_bytes()
    # Block a real scan after it acquires the lock, before publication.
    feed.rename("saved.csv")
    os.mkfifo(feed)
    for interrupt in [True, False]:
        with subprocess.Popen([binary, "status", "--refresh"], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env={"PATH": os.environ["PATH"]}) as writer:
            try:
                for _ in range(500):
                    try:
                        pipe = os.open(feed, os.O_WRONLY | os.O_NONBLOCK)
                        break
                    except OSError as e:
                        if e.errno != errno.ENXIO or writer.poll() is not None:
                            raise
                        time.sleep(0.01)
                else:
                    raise AssertionError("scan never opened source")
                with os.fdopen(pipe, "wb") as stream:
                    assert status()[0]["data"] == "fresh"
                    status("--refresh", code=2)
                    if interrupt:
                        writer.terminate()
                    else:
                        config.write_text(yaml+"# changed mid-read\n")
                        stream.write(Path("saved.csv").read_bytes())
                out, err = writer.communicate(timeout=5)
                assert not out and (writer.returncode < 0 if interrupt else writer.returncode == 2), err
                assert state.read_bytes() == original
            finally:
                if writer.poll() is None:
                    writer.kill()
    Path("saved.csv").replace(feed)
    config.write_text(yaml)
    config.write_text(yaml+"# changed\n")
    assert status()[0]["monitor"] == "never_checked"
    config.write_text(yaml)
    copied = Path("copied")
    copied.mkdir()
    shutil.copy(config, copied)
    shutil.copytree(".onto", copied / ".onto")
    assert status(ONTO_DIR=str(copied))[0]["monitor"] == "never_checked"
    os.link(state, "linked")
    status(code=2)
    status("--refresh", code=2)
    Path("linked").unlink()
    state.write_bytes(original + b" " * 1024)
    status(code=2, ONTO_MAX_RESULT_BYTES="1024")
    state.write_text("{")
    status(code=2)
    refresh(0)
    state.rename("private")
    state.symlink_to("../private")
    status(code=2)
    status("--refresh", code=2)
    state.unlink()
    config.write_text(yaml.replace("purposes:", "  broken: {source: absent.csv, key: id, properties: {id: {}}}\npurposes:"))
    rows = status("--refresh", "--check", code=1)
    assert [r["source"] for r in rows] == ["unavailable", "reachable"]
    assert rows[0]["data"] == "unconfigured"
    config.write_text(yaml)
    Path("prior.yaml").write_text(yaml.split("    freshness:")[0]+"purposes:"+yaml.split("purposes:")[1])
    diff = subprocess.run([binary, "diff", "--from", "prior.yaml", "--check", "--json"], capture_output=True, text=True)
    assert diff.returncode == 1 and any(c["kind"] == "status" and c["severity"] == "expand"
                                        for c in json.loads(diff.stdout)["changes"])
    feed.write_text(header+"A12,7,2020-01-01T00:00:00Z\n")
    refresh()
    if "--browser" in sys.argv:
        with serve(binary, Path.cwd(), "planning") as (url, token, _, _):
            subprocess.run(["node", ROOT / "tests/explorer.cjs", "freshness", url, binary],
                           input=token, text=True, check=True, timeout=60)
print("Source status passed")
