"""Exercise the installed binary. --postgres starts its own private cluster."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(sys.argv[1]).resolve()
ENV = {k: os.environ[k] for k in ("PATH", "HOME", "USER") if k in os.environ}


def run(*args, fail=False, **settings):
    p = subprocess.run([BINARY, *args], env=ENV | settings, timeout=120,
                       capture_output=True, text=True)
    assert (p.returncode != 0) == fail, (args, p.stdout, p.stderr)
    return p.stderr if fail else p.stdout


def discovery():
    Path("data").mkdir()
    csv = Path("data/Customer.csv")
    csv.write_text("id,phone,phone\n001,secret,secret\n")
    assert "row 1" in run("init", "data", fail=True)
    csv.write_text("id,phone\n001,secret,extra\n")
    assert "row 2" in run("init", "data", fail=True)
    csv.write_text('id,phone\n001,"secret\n')
    assert "row 2" in run("init", "data", fail=True)
    for bad_key in ("001", ""):
        csv.write_text(f"id,name\n001,Ana\n{bad_key},Ion\n")
        run("init", "data", fail=True)
    csv.write_text("id,other_id,phone\n001,1,secret\n002,2,secret\n")
    assert "Customer=<column>" in run("init", "data", fail=True)
    assert not Path("ontology.yaml").exists()
    assert "secret" not in run("init", "data", "Customer=id")
    assert {".onto/", "audit.log"} <= set(Path(".gitignore").read_text().splitlines())
    config = Path("ontology.yaml")
    original = config.read_text()
    assert "identifier" in original and "secret" not in original
    run("test")
    assert "001" not in run("query", "local", "select * from customer")
    revised = original.replace("reads: []", "reads: [Customer.id]")
    config.write_text(revised)
    run("init", "data", fail=True)
    assert config.read_text() == revised
    run("test", fail=True)
    csv.write_text("id,other_id,phone,private\n001,1,secret,hidden\n")
    assert json.loads(run("get", "local", "Customer", "001")) == {"id": "001"}
    run("query", "local", "select private from customer", fail=True)
    config.unlink()
    Path("onto.tests.yaml").write_text("# keep me")
    run("init", "data", "Customer=id")
    assert Path("onto.tests.yaml").read_text() == "# keep me"


def mcp(purpose, **settings):
    with subprocess.Popen([BINARY, "mcp", purpose], env=ENV | settings,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
        def rpc(method, params, number=None):
            req = dict(jsonrpc="2.0", method=method, params=params)
            if number is not None:
                req["id"] = number
            print(json.dumps(req), file=p.stdin, flush=True)
            if number is not None:
                response = json.loads(p.stdout.readline())
                assert response["id"] == number, response
                return response["result"]

        rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                               clientInfo=dict(name="release", version="1")), 1)
        rpc("notifications/initialized", {})
        tools = {t["name"] for t in rpc("tools/list", {}, 2)["tools"]}
        assert not tools.intersection({"history", "explain"})
        assert ("act_CorrectPrice" in tools) == (purpose == "listing-maintenance")
        args = dict(object="Agent", key="100", justification="contact")
        result = rpc("tools/call", dict(name="get", arguments=args), 3)
        agent = json.loads(result["content"][0]["text"])
        assert agent["name"] == "Ana Pop"
        assert ("phone" in agent) == (purpose == "agent-outreach")
        if purpose == "agent-outreach":
            args = dict(key="1", price=999, reason="denied")
            assert rpc("tools/call", dict(name="act_CorrectPrice", arguments=args), 4)["isError"]
        p.stdin.close()
        assert p.wait(timeout=10) == 0


def correction(**settings):
    shutil.copytree(ROOT / "data", "data")
    for name in ("ontology.yaml", "onto.tests.yaml"):
        shutil.copy(ROOT / name, name)

    def hashes():
        return {f: hashlib.sha256(f.read_bytes()).digest()
                for f in Path("data").rglob("*") if f.is_file()}

    before = hashes()
    for purpose in ("listing-maintenance", "agent-outreach"):
        mcp(purpose, **settings)
    assert len(Path("audit.log").read_text().splitlines()) == 1
    act = ("act", "listing-maintenance", "CorrectPrice", "1")
    assert "price > 0" in run(*act, '{"price":-1}', "invalid", fail=True, **settings)
    assert json.loads(run("history", "Listing", "1", **settings)) == []
    run(*act, '{"price":125000}', "approved", **settings)
    assert json.loads(run("get", "owner", "StreetStats", "10", **settings))["total_price"] == 335000
    edit, = json.loads(run("history", "Listing", "1", **settings))
    assert edit["before"]["price"] == "120000" and edit["after"]["price"] == 125000
    assert edit["reason"] == "approved" and hashes() == before
    run(*act, '{"price":130000}', "revised", **settings)
    log = json.loads(run("history", "Listing", "1", **settings))
    assert [e["after"]["price"] for e in log] == [125000, 130000]
    assert log[1]["before"]["price"] == "125000"
    assert json.loads(run("get", "owner", "StreetStats", "10", **settings))["total_price"] == 340000
    if "DATABASE_URL" not in settings:
        with sqlite3.connect(".onto/edits.sqlite") as db:
            for sql in ("DELETE FROM edits", "UPDATE edits SET reason = 'changed'"):
                try:
                    db.execute(sql)
                except sqlite3.IntegrityError as e:
                    assert "append-only" in str(e)
                else:
                    raise AssertionError(sql)


def offline():
    events = (ROOT / "demo.cast").read_text().splitlines()
    recorded = "".join(json.loads(line)[2] for line in events[2:-1]).replace("\r\n", "\n")
    for _ in range(2):
        output = run("demo", ONTO_DIR="missing", DATABASE_URL="invalid", OPENLINEAGE_URL="invalid")
        assert output == recorded
        assert "1 edit" in output and "Hidden by policy" in output
        assert not list(Path.cwd().iterdir())
    for name in ("ontology.yaml", "onto.tests.yaml"):
        shutil.copy(ROOT / name, name)
    assert "requires justification" in run("explain", "agent-outreach", "Agent.phone")
    run("test", DATABASE_URL="invalid")
    suite = Path("onto.tests.yaml")
    suite.write_text(suite.read_text().replace('key: "1"', 'key: "404"'))
    run("test", fail=True)
    suite.write_text("cases: []")
    run("test", fail=True)
    run("explain", "missing", "Agent.phone", fail=True)
    run("history", "Listing", "1", DATABASE_URL="invalid", fail=True)
    assert not Path(".onto").exists()


def postgres():
    subprocess.run(["initdb", "-D", "pg", "-U", "onto", "-A", "trust"], check=True)
    socket = str(Path.cwd())
    subprocess.run(["pg_ctl", "-D", "pg", "-o", f"-h '' -k '{socket}'", "-l", "pg.log", "start"], check=True)
    try:
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "onto_test"], check=True)
        correction(DATABASE_URL="postgres://onto@localhost/onto_test?host=" + quote(socket, safe=""))
    finally:
        subprocess.run(["pg_ctl", "-D", "pg", "stop"], check=True)


for scenario in [offline, discovery, correction] + ([postgres] if "--postgres" in sys.argv else []):
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        try:
            scenario()
            print(scenario.__name__, "passed")
        finally:
            os.chdir(ROOT)
