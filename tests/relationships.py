"""Cross-source relationship discovery and optional Chrome review."""
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from guided import terminal
from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
spec = (ROOT / "docs/specs/relationship-discovery.md").read_text()
opening = spec.split("```yaml\n")[1].split("```")[0]
config = Path("ontology.yaml")


def run(*args, fail=False, **env):
    p = subprocess.run([binary, *args], env={"PATH": os.environ["PATH"], **env},
                       text=True, capture_output=True, timeout=30)
    assert (p.returncode != 0) == fail, (args, p.stdout, p.stderr)
    if fail:
        assert not p.stdout and "panicked" not in p.stderr, p
    return p.stderr if fail else p.stdout


def scan(*args, **opts):
    return run("discover", "--links", *args, **opts)


def review():
    args = ["--links", "local"]
    with terminal(binary, args, "n\n", command="discover") as (proc, output):
        assert proc.wait(timeout=5) == 0 and "Review suggestions" in output and "listening on" not in output
    with terminal(binary, args, "y\n", command="discover") as (_, output):
        url = re.search(r"Author\s+(http://\S+/)", output)[1]
        token = Path(re.search(r"cat '([^']+)'", output)[1]).read_text()
        assert token not in output
        request = Request(url+"author", data=b'{"operation":"open"}', headers={"Content-Type": "application/json"})
        try:
            urlopen(request, timeout=5)
            raise AssertionError("anonymous report")
        except HTTPError as e:
            assert e.code == 401
        request.add_header("Authorization", "Bearer " + token)
        with urlopen(request, timeout=5) as response:
            opened = json.load(response)
            report = opened["scan"]
        assert report["purpose"] == "local" and len(report["items"]) == 1
        assert not any(s in json.dumps(report) for s in ["shop.db", "Ana", "operations.xlsx"])
        if "--browser" in sys.argv:
            subprocess.run(["node", ROOT / "tests/author.cjs", url, "export.yaml", "links"],
                           input=token, text=True, check=True, timeout=60)
        assert config.read_text() == opening
        config.write_text(opening+"# external change\n")
        request.data = json.dumps({"operation": "export", "model": opened["model"]}).encode()
        with urlopen(request, timeout=5) as response:
            assert "Project changed" in json.load(response)["error"]
        assert config.read_text().endswith("# external change\n")
    config.write_text(opening)
    if "--browser" in sys.argv:
        assert "evidence" not in Path("export.yaml").read_text()
        Path("export.yaml").replace(config)
        with serve(binary, Path.cwd(), "local") as (url, token, _, _):
            subprocess.run(["node", ROOT / "tests/explorer.cjs", "links", url],
                           input=token, text=True, check=True, timeout=60)
    else:
        config.write_text(opening.replace("  buyers:", "    links: {buyer: {via: buyer_id, to: buyers}}\n  buyers:"))


def walkthrough():
    shutil.copy(ROOT / "tests/operations.xlsx", ".")
    db = sqlite3.connect("shop.db")
    db.executescript(spec.split('sqlite3 shop.db "')[1].split('"')[0])
    db.close()
    config.write_text(opening)
    scan(fail=True)
    scan("missing", fail=True)
    assert not Path(".onto").exists()
    report = scan("local")
    assert "orders.buyer_id → buyers.id" in report and "2 of 2" in report and "Review" in report
    assert not any(s in report for s in ("shop.db", "Ana", "Review suggestions"))
    assert "buyers" not in scan("support")
    config.write_text(opening.replace("buyer_id: {type: text}", "buyer_id: {type: text, tags: [identifier]}"))
    assert "buyer_id" not in scan("local") and not Path("audit.log").exists()
    config.write_text(opening.replace("buyers.id, ", "").replace("shop.db", "unavailable.db"))
    assert "buyers" not in scan("local")
    config.write_text(opening.replace("shop.db", "unavailable.db"))
    assert "unavailable.db" not in scan("local", fail=True)
    config.write_text(opening)
    review()
    assert "No relationship suggestions" in scan("local")
    for key in ("001", "002"):
        assert json.loads(run("get", "local", "orders", key))["buyer"]["name"] == "Ana"
        assert "buyer" not in json.loads(run("get", "support", "orders", key))


def coverage():
    model = """objects:
  orders:
    source: orders.csv
    key: id
    properties: {id: {}, buyer_id: {}, ref: {}}
  buyers: {source: buyers.csv, key: id, properties: {id: {}}}
purposes: {local: {reads: ['*']}}
actions:
  Correct: {on: orders, set: [buyer_id], purposes: [local]}
"""
    config.write_text(model)
    keys = [str(9007199254740993+i) for i in range(10)]
    Path("buyers.csv").write_text("id\n"+"\n".join(keys)+"\n")
    Path("orders.csv").write_text("id,buyer_id,ref\n"+"".join(f"{i},{k},{k}\n" for i, k in enumerate(keys)))
    report = scan()
    assert "High" in report and "values only" in report and keys[0] not in report
    scan(fail=True, ONTO_MAX_RESULT_ROWS="1")
    more = "".join(f"  extra{i}: {{source: buyers.csv, key: id, properties: {{id: {{}}}}}}\n" for i in range(3))
    config.write_text(model.replace("purposes:", more+"purposes:", 1))
    scan(fail=True, ONTO_MAX_RESULT_BYTES="1024")
    config.write_text(model)
    run("act", "local", "Correct", "0", '{"buyer_id":"unmatched-private"}', "test")
    report = scan()
    assert "9 of 10" in report and "1 unmatched" in report and "unmatched-private" not in report
    config.write_text(model.replace("purposes:", "  buyer: {source: buyers.csv, key: id, properties: {id: {}}}\npurposes:", 1))
    report = scan()
    assert "competing destinations" in report and "High" not in report
    assert report.index("→ buyer.id") < report.index("→ buyers.id")
    Path("buyers.csv").write_text("id\n1\n1\n")
    assert "duplicate visible key" in scan()


def integers():
    db = sqlite3.connect("large.db")
    db.executescript("""
        CREATE TABLE buyers (id INTEGER PRIMARY KEY);
        CREATE TABLE orders (id INTEGER PRIMARY KEY, buyer_id INTEGER, other TEXT);
        INSERT INTO buyers VALUES (9007199254740993), (-1);
        INSERT INTO orders VALUES (1,9007199254740993,'-1'),(2,9007199254740992,'-1'),(3,-1,'-1'),(4,NULL,'-1');
    """)
    db.close()
    config.write_text("""objects:
  orders:
    source: sqlite://./large.db#orders
    key: id
    properties: {id: {}, buyer_id: {}, other: {}}
  buyers: {source: sqlite://./large.db#buyers, key: id, properties: {id: {}}}
purposes: {local: {reads: ['*']}}
""")
    report = scan()
    assert "2 of 3" in report and "1 unmatched · 1 null" in report and "9007199" not in report, report


def pair_limit():
    Path("rows.csv").write_text("id,ref\n1,1\n")
    def model(n):
        objects = "".join(f"  t{i}: {{source: rows.csv, key: id, properties: {{id: {{}}, ref: {{}}}}}}\n"
                          for i in range(n))
        return "objects:\n"+objects+"purposes: {local: {reads: ['*']}}\n"
    config.write_text(model(33))
    assert "narrower purpose" in scan(fail=True)
    config.write_text(model(32))
    assert "No relationship suggestions" in scan()


with tempfile.TemporaryDirectory() as tmp:
    for case in (walkthrough, coverage, integers, pair_limit):
        folder = Path(tmp) / case.__name__
        folder.mkdir()
        os.chdir(folder)
        case()
print("Relationship discovery passed")
