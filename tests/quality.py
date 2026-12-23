"""Run the quality spec against a disposable local project and its real status store."""
import fcntl
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit

from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
spec = (ROOT / "docs/specs/data-quality.md").read_text()
yaml = spec.split("```yaml\n")[1].split("```")[0]
healthy, changed = re.findall(r"<<'JSON'\n(.*?)\nJSON", spec, re.S)
config = Path("ontology.yaml")
feed = Path("listings.json")
state = Path(".onto/status.json")


def status(*args, code=0):
    p = subprocess.run([binary, "status", "--json", *args], capture_output=True, text=True, timeout=15)
    assert p.returncode == code, (args, p.stdout, p.stderr)
    assert not any(x in p.stdout + p.stderr for x in ["withdrawn", "active", "panicked", "listings.json"])
    if code == 2:
        assert not p.stdout
        return
    report = json.loads(p.stdout)
    assert report["version"] == 2
    return next(r["quality"] for r in report["objects"] if r["object"] == "Listing")


def refresh(code=1):
    return status("--refresh", "--check", code=code)


def promote(observation, code=2):
    return status("--promote", "Listing", "--observation", observation, code=code)


def post(path, body, session=None):
    c = http.client.HTTPConnection(urlsplit(url).netloc, timeout=8)
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + token}
    if session:
        headers["Mcp-Session-Id"] = session
    c.request("POST", path, json.dumps(body), headers)
    r = c.getresponse()
    data = r.read()
    assert r.status == 200, data
    return r.headers.get("Mcp-Session-Id"), json.loads(data)


def describe():
    session, _ = post("/mcp", dict(jsonrpc="2.0", id=1, method="initialize", params={}))
    _, result = post("/mcp", dict(jsonrpc="2.0", id=2, method="tools/call",
                                  params=dict(name="describe", arguments={})), session)
    return json.loads(result["result"]["content"][0]["text"])["objects"]["Listing"]


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    os.environ.pop("ONTO_DIR", None)
    config.write_text(yaml)
    assert status("--check", code=1)["monitor"] == "never_checked"
    assert not state.exists()
    feed.write_text(healthy)
    subprocess.run([binary, "drift", "--baseline", "schema.json"], check=True)
    feed.write_text(healthy.replace('"price":', '"asking":'))
    drift = json.loads(subprocess.check_output([binary, "drift", "--from", "schema.json", "--json"]))
    assert any(a["reference"] == "quality Listing" for f in drift["findings"] for a in f["affected"])
    feed.write_text(healthy)
    Path("prior.yaml").write_text(yaml)
    config.write_text(yaml.replace("Listing.id, Listing.status", "Listing.*"))
    diff = json.loads(subprocess.check_output([binary, "diff", "--from", "prior.yaml", "--json"]))
    assert any(c["kind"] == "quality_status" and c["severity"] == "expand" for c in diff["changes"])
    config.write_text(yaml)
    first = refresh()
    assert first["anomalies"]["typical_price"]["current"] == 150
    assert first["anomalies"]["volume"]["state"] == "unbaselined"
    assert first["anomalies"]["statuses"]["current"] == 2
    assert "active" not in state.read_text()
    assert Path(".onto/quality.key").stat().st_mode & 0o777 == 0o600
    second = refresh()
    saved = state.read_bytes()
    directory = os.open(".onto", os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        promote(second["promotion_id"])
        status("--refresh", code=2)
    finally:
        os.close(directory)
    promote(first["promotion_id"])
    assert saved == state.read_bytes()
    feed.unlink()
    approved = promote(second["promotion_id"], 0)
    assert approved["baseline_at"] and approved["promotion_id"] is None
    promote(second["promotion_id"])
    status("--check")
    assert refresh()["anomalies"]["volume"]["state"] == "unknown"
    feed.write_text(changed)
    for _ in range(2):
        q = refresh(0)
        assert q["anomalies"]["volume"]["delta_pct"] == -50
        assert q["anomalies"]["typical_price"]["delta_pct"] == 100
        assert q["anomalies"]["statuses"]["added"] == 1
        assert q["baseline_at"] == approved["baseline_at"]
    feed.write_text(changed.replace("300", "-1", 1))
    failed = refresh()
    assert failed["rules"]["positive"]["violations"] == 1 and failed["promotion_id"] is None
    for purpose in ("public", "planning"):
        with serve(binary, Path.cwd(), purpose) as (url, token, _, _):
            item = describe()
            if purpose == "public":
                assert "quality" not in item
            else:
                assert set(item["quality"]) == {"state", "checked_at"} and item["quality"]["state"] == "fail"
                if "--browser" in sys.argv:
                    subprocess.run(["node", ROOT / "tests/explorer.cjs", "quality", url, binary],
                                   input=token, text=True, check=True, timeout=60)
    feed.write_text(healthy)
    assert all(v["state"] == "pass" for v in refresh(0)["anomalies"].values())
    before = state.read_bytes()
    damaged = json.loads(before)
    del damaged["objects"]["Listing"]["quality"]["baseline"]["metrics"]["volume"]
    state.write_text(json.dumps(damaged))
    status("--refresh", code=2)
    state.write_bytes(before)
    Path(".onto/quality.key").unlink()
    assert status("--check", code=1)["monitor"] == "never_checked"
    assert refresh()["baseline_at"] is None
    state.write_text("{")
    status("--refresh", code=2)
    assert state.read_text() == "{"
    state.unlink()
    for bad in ["{assert: 'abs(price) > 0'}", "{assert: 'price > 1; SELECT 1'}",
                "{assert: 'unknown_field < 5'}", "{assert: 'EXISTS (SELECT 1)'}",
                "{field: price, min: 9, max: 1}", "{field: price, allowed: [1, text]}",
                "{field: price, unique: true}\n        priced: {field: id, required: true}"]:
        config.write_text(yaml.replace("{field: price, required: true}", bad))
        status(code=2)
    more = yaml.replace("    quality:", """    links: {agent: {via: id, to: Agent}}
    quality:""").replace("      rules:", """      rules:
        reference: {field: status, unique: true}
        invalid_math: {assert: 'price / (id - 1) > 0'}
        discount: {assert: 'price <= 150 AND id > 0'}
        linked: {link: agent, exists: true}""").replace("purposes:", """  Agent:
    source: agents.csv
    key: id
    properties: {id: {}}
purposes:""")
    config.write_text(more)
    target = Path("agents.csv")
    target.write_text("id\n1\n2\n3\n")
    rules = refresh()["rules"]
    assert rules["invalid_math"]["state"] == "unknown"
    assert [rules[n]["violations"] for n in ["reference", "discount", "linked"]] == [4, 2, 1], rules
    with serve(binary, Path.cwd(), "planning") as (url, token, _, _):
        assert "quality" not in describe()
    target.unlink()
    assert refresh()["rules"]["linked"]["state"] == "unknown"
    with serve(binary, Path.cwd(), author=True) as (url, token, _, _):
        _, doc = post("/author", {"operation": "open"})
        model = doc["model"]
        model["purposes"]["planning"]["reads"].append("Agent.id")
        _, out = post("/author", dict(operation="export", model=model))
        assert "price <= 150" in out["yaml"] and "missing_price" in out["yaml"]
    options = dict(ONTO_AUTHOR_MODEL="fixture", ONTO_AUTHOR_BASE_URL="http://127.0.0.1:1/v1")
    with serve(binary, Path.cwd(), "--assist", author=True, **options) as (url, token, _, _):
        _, doc = post("/author", {"operation": "open"})
        for include in (False, True):
            parts = ["objects/Listing"] + (["objects/Listing/quality"] if include else [])
            _, prepared = post("/author", dict(operation="prepare", model=doc["model"], tab=doc["assist"]["tab"],
                                              include=parts, history=[], prompt="check", bindings={}))
            assert ("price <= 150" in str(prepared["messages"])) == include
    config.write_text(yaml.replace("actions: {}", """actions:
  Correct: {on: Listing, set: [price], rules: ["price > 0"], purposes: [planning]}"""))
    feed.write_text(changed.replace("300", "-1", 1))
    subprocess.run([binary, "act", "planning", "Correct", "1", '{"price":100}', "repair"], check=True,
                   capture_output=True, timeout=15)
    assert refresh()["rules"]["positive"]["violations"] == 1
    with serve(binary, Path.cwd(), "planning") as (url, token, _, _):
        assert "quality" not in describe()
print("Data quality passed")
