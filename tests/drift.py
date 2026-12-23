"""Schema contract and authenticated repair, with optional keyboard checks."""
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from urllib.request import Request, urlopen

from guided import ROOT, terminal

binary = Path(sys.argv[1]).resolve()
spec = (ROOT / "docs/specs/schema-drift.md").read_text()
opening = spec.split("```yaml\n")[1].split("```")[0]
config = Path("ontology.yaml")
base = Path("schema.json")
args = ["--from", str(base)]


def run(*cmd, code=0, **env):
    p = subprocess.run([binary, *cmd], text=True, capture_output=True, timeout=30,
                       env={"PATH": os.environ["PATH"], **env})
    assert p.returncode == code, (cmd, p.stdout, p.stderr)
    if code == 2:
        assert not p.stdout and "panicked" not in p.stderr
    return p.stdout


def check(code=0):
    return json.loads(run("drift", *args, "--json", "--check", code=code))


def review(db):
    with terminal(binary, [*args, "--review"], "y\n", command="drift") as (_, output):
        url = re.search(r"Author\s+(http://\S+/)", output)[1]
        token = Path(re.search(r"cat '([^']+)'", output)[1]).read_text()

        def call(operation, **kw):
            req = Request(url+"author", data=json.dumps(dict(operation=operation, **kw)).encode(),
                          headers={"Content-Type": "application/json", "Authorization": "Bearer "+token})
            with urlopen(req, timeout=10) as response:
                return json.load(response)

        data = call("open")
        assert "private" not in data["scan"]
        model = json.loads(json.dumps(data["model"]).replace("customer_id", "client_id"))
        approvals = ["orders.customer_id → client_id", "sales reads orders.client_id"]

        def export():
            return call("export", model=model, approvals=approvals)

        assert "error" in call("export", model=model, approvals=approvals[:1])
        model["purposes"]["support"]["reads"].append("orders.client_id")
        assert "error" in export()
        model["purposes"]["support"]["reads"].pop()
        result = export()
        assert "yaml" in result, result
        before = base.read_bytes()
        base.write_bytes(before+b" ")
        assert "error" in export()
        base.write_bytes(before)
        config.write_text(opening+"# changed\n")
        assert "error" in export()
        config.write_text(opening)
        db.execute("ALTER TABLE orders ADD COLUMN another TEXT")
        assert "error" in export()
        assert not check(1)["suggestions"]
        db.execute("ALTER TABLE orders DROP COLUMN another")
        Path(".onto").mkdir(exist_ok=True)
        store = Path(".onto/edits.sqlite")
        edits = sqlite3.connect(store)
        edits.executescript("""CREATE TABLE edits(object TEXT,after TEXT);
            INSERT INTO edits VALUES('orders','{"customer_id":"secret"}');""")
        edits.close()
        assert "error" in export()
        assert check(1)["suggestions"][0]["blocker"]
        store.unlink()
    if "--browser" in sys.argv:
        with terminal(binary, [*args, "--review"], "y\n", command="drift") as (_, output):
            url = re.search(r"Author\s+(http://\S+/)", output)[1]
            token = Path(re.search(r"cat '([^']+)'", output)[1]).read_text()
            subprocess.run(["node", ROOT / "tests/author.cjs", url, "export.yaml", "drift"],
                           input=token, text=True, check=True, timeout=60)
            assert Path("export.yaml").read_text() == result["yaml"]
    return result["yaml"]


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    db = sqlite3.connect("shop.db")
    db.executescript(spec.split('sqlite3 shop.db "')[1].split('"')[0])
    config.write_text(opening)
    run("drift", "--baseline", base)
    assert base.stat().st_mode & 0o777 == 0o600
    assert all(s not in base.read_text() for s in ["007", "shop.db"])
    assert check()["findings"] == []
    run("drift", "--baseline", base, code=2)
    Path("link").symlink_to(base)
    run("drift", "--baseline", "link", code=2)
    Path("bad").write_text('{"version":1,"version":2}')
    run("drift", "--from", "bad", code=2)
    db.execute("ALTER TABLE orders RENAME COLUMN customer_id TO client_id")
    db.execute("UPDATE orders SET client_id=NULL")
    db.commit()
    assert not check(1)["suggestions"]
    db.execute("UPDATE orders SET client_id='007'")
    db.commit()
    report = check(1)
    assert report == check(1)
    assert report["suggestions"][0]["new"] == "client_id"
    assert "sales reads orders.customer_id" in str(report)
    assert "via customer_id" in str(report)
    run("drift", "--check", code=1)
    config.write_text(opening.replace("orders.id, orders.customer_id", "orders.*")
                      .replace("customer_id: {}", "customer_id: {tags: [identifier]}"))
    assert check(1)["suggestions"][0]["grants"] == ["sales reads orders.client_id"]
    config.write_text(opening.replace("actions: {}", """actions:
  Fix: {on: orders, set: [customer_id], rules: ["customer_id IS NOT NULL"], purposes: [sales]}"""))
    action = check(1)
    assert action["suggestions"][0]["blocker"] and "Fix sets customer_id" in str(action)
    config.write_text(opening.replace("purposes:", """  totals:
    sql: SELECT id, customer_id FROM orders
    key: id
    properties: {id: {}, customer_id: {}}
  summary:
    sql: SELECT id FROM totals
    key: id
    properties: {id: {}}
purposes:"""))
    sql = check(1)
    assert sql["suggestions"][0]["blocker"] and "SQL summary" in str(sql)
    config.write_text(opening)
    config.write_text(review(db))
    assert not check(1)["suggestions"]
    assert json.loads(run("get", "sales", "orders", "001"))["customer"]["id"] == "007"
    assert json.loads(run("get", "support", "orders", "001")) == {"id": "001"}
    run("drift", "--baseline", "next")
    Path("next").replace(base)
    assert not check()["findings"]
    db.execute("ALTER TABLE orders ADD COLUMN unused TEXT")
    assert check()["findings"][0]["kind"] == "added"
    db.executescript("DROP TABLE orders; CREATE TABLE orders (id TEXT PRIMARY KEY NOT NULL, client_id INTEGER);")
    assert any(f["kind"] == "type" for f in check(1)["findings"])
    db.executescript("DROP TABLE orders; CREATE TABLE orders (id TEXT PRIMARY KEY NOT NULL, client_id TEXT NOT NULL);")
    assert any(f["kind"] == "nullability" for f in check(1)["findings"])
    db.execute("DROP TABLE orders")
    assert any(f["kind"] == "missing_source" for f in check(1)["findings"])
    db.close()
    Path("shop.db").unlink()
    run("drift", *args, "--json", code=2)
    config.write_text(opening.split("  customers:")[0].split("    links:")[0].replace(
        "sqlite://./shop.db#orders", "orders.csv")+"purposes: {local: {reads: ['*']}}\nactions: {}\n")
    Path("orders.csv").write_text("id,customer_id\n1,2\n1,3\n")
    assert "invalid_key" in run("drift", "--check", code=1)
    Path("orders.csv").write_text("customer_id,id\n2,1\n3,2\n")
    run("drift", "--baseline", "csv.json")
    Path("orders.csv").write_text("id,customer_id\n1,2\n2,3\n")
    run("drift", "--from", "csv.json", "--check")
    Path("orders.csv").write_text("id,client_id\n1,\n2,\n")
    assert not json.loads(run("drift", "--from", "csv.json", "--json"))["suggestions"]
    config.write_text(config.read_text().replace("orders.csv", "orders.json"))
    Path("orders.json").write_text('{"id":1,"customer_id":2}\n')
    run("drift", "--baseline", "sparse.json")
    Path("orders.json").write_text('{"id":1,"client_id":2}\n')
    sparse = json.loads(run("drift", "--from", "sparse.json", "--check", "--json", code=1))
    assert not sparse["suggestions"] and "unobserved" in str(sparse)
    shutil.copy(ROOT / "tests/operations.xlsx", ".")
    config.write_text((ROOT / "docs/specs/relationship-discovery.md").read_text().split("```yaml\n")[1]
                      .split("  buyers:")[0]+"purposes: {local: {reads: ['*']}}\nactions: {}\n")
    run("drift", "--check")
print("Drift checks passed")
