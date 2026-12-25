"""Exercise the installed binary. --postgres starts its own private cluster."""
from contextlib import contextmanager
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
LISTINGS = ROOT / "examples/listings"
BINARY = Path(sys.argv[1]).resolve()
ENV = {k: os.environ[k] for k in ("PATH", "HOME", "USER") if k in os.environ}


def run(*args, fail=False, **settings):
    p = subprocess.run([BINARY, *args], env=ENV | settings, timeout=120,
                       capture_output=True, text=True)
    assert (p.returncode != 0) == fail, (args, p.stdout, p.stderr)
    return p.stderr if fail else p.stdout


def google_auth():
    home = Path.cwd()
    env = dict(HOME=str(home), ONTO_DIR="/missing")
    for command in ["status", "login"]:
        assert "google-client.json" in run("auth", command, "google", fail=True, **env)
    client = home / ".config/onto/google-client.json"
    client.parent.mkdir(parents=True)
    client.write_text('{"web":{"client_secret":"private-example"}}')
    client.chmod(0o600)
    error = run("auth", "login", "google", fail=True, **env)
    assert "Desktop app" in error and "private-example" not in error
    for token in ["", "bad value", "bad\nvalue"]:
        error = run("init", "sheets://sales", SALES_SPREADSHEET_ID="doc", SALES_ACCESS_TOKEN=token,
                    HOME=str(home), fail=True)
        assert "SALES_ACCESS_TOKEN" in error and "google-client.json" not in error
    assert not Path("ontology.yaml").exists()


def http_sources():
    url = "https://127.0.0.1/orders"
    run("init", url, "--alias", "shop", "--auth", "none", SHOP_HTTP_URL=url, fail=True)
    assert not Path("ontology.yaml").exists()
    Path("ontology.yaml").write_text("""objects:
  orders:
    source: rest://shop
    key: id
    http: {auth: bearer, items: data, cursor: {param: after, next: next_cursor}}
    properties: {id: {type: text}}
purposes:
  local: {reads: [orders.id]}
actions: {}
""")
    run("doctor")
    run("doctor", "--connect", fail=True)
    run("snapshot", "create", fail=True)
    assert not Path(".onto/versions").exists()


def interactive():
    import pty

    env = ENV | dict(ONTO_DIR="/missing", DATABASE_URL="bad", ONTO_STRIPE_TEST_KEY="bad",
                     ONTO_FIXTURE_PORT="bad", OPENLINEAGE_URL="bad", HTTPS_PROXY="bad")
    assert "onto demo" in run("demo", "--interactive", fail=True)
    report = Path.cwd() / "demo.html"
    for answers, outcome, writes in [
        (b"quit\n", "No request submitted", None),
        (b"submit\n\x04", "pending", 0),
        (b"submit\napprove\nquit\n", "pending_reconciliation", 1),
        (b"submit\n\nwrong\nreject\n", "rejected", 0),
        (b"submit\napprove\nreconcile\n", "refunded", 1),
    ]:
        master, slave = pty.openpty()
        try:
            os.write(master, answers)
            args = [BINARY, "demo", "--interactive"]
            if writes is not None:
                args.extend(["--output", report])
            p = subprocess.run(args, stdin=slave, env=env, cwd="/", capture_output=True, timeout=15, text=True)
            assert p.returncode == 0 and outcome in p.stdout, p
            if writes is not None:
                assert f"Final status {outcome} · provider writes: {writes}" in p.stdout
                html = report.read_text()
                assert outcome in html and "Simulation" in html and "Charge.customer · denied" in html
                assert report.stat().st_mode & 0o777 == 0o600
                report.unlink()
        finally:
            os.close(master)
            os.close(slave)


def lineage():
    from http.server import BaseHTTPRequestHandler, HTTPServer
    from threading import Thread

    events = []

    class Receiver(BaseHTTPRequestHandler):
        def do_POST(self):
            events.append((self.path, json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            self.send_error(503)

    run("init")
    with HTTPServer(("127.0.0.1", 0), Receiver) as server:
        server.timeout = 5
        thread = Thread(target=server.handle_request)
        thread.start()
        result = run("query", "local", "select price from listing",
                     OPENLINEAGE_URL=f"http://127.0.0.1:{server.server_port}/")
        thread.join()
    assert "120000" in result
    assert len(events) == 1 and events[0][0] == "/api/v1/lineage"
    assert events[0][1]["eventType"] == "COMPLETE"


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
    choices = run("init", "data", fail=True)
    assert "Customer=id" in choices and "Customer=other_id" in choices
    assert "Customer=phone" not in choices and "secret" not in choices
    assert not Path("ontology.yaml").exists()
    assert "secret" not in run("init", "data", "Customer=id")
    assert ".onto/" in Path(".gitignore").read_text().splitlines()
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


@contextmanager
def session(purpose, **settings):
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
        try:
            yield rpc
        finally:
            p.stdin.close()
            assert p.wait(timeout=10) == 0


def mcp(purpose, **settings):
    with session(purpose, **settings) as rpc:
        tools = {t["name"] for t in rpc("tools/list", {}, 2)["tools"]}
        # The baseline predates activity runs. Keep the common read and denial
        # checks below on both binaries, and require the full API on the candidate.
        if "--baseline" not in sys.argv:
            assert {"start_run", "complete_run", "get_run", "list_runs"} <= tools
            def activity(name, number, **kwargs):
                return rpc("tools/call", dict(name=name, arguments=kwargs), number)
            rid = json.loads(activity("start_run", 20, objective="check delivery")["content"][0]["text"])["run_id"]
            assert activity("query", 21, run_id=rid, sql="SELECT * FROM private_missing")["isError"]
            activity("query", 22, run_id=rid, sql="SELECT 42 AS private_literal")
            activity("complete_run", 23, run_id=rid, status="completed", conclusion="checked")
            assert activity("query", 24, run_id=rid, sql="SELECT 1")["isError"]
            journal = json.loads(activity("get_run", 25, run_id=rid)["content"][0]["text"])
            assert journal["reported_conclusion"] == "checked" and "private_" not in str(journal)
            assert [e["outcome"] for e in journal["events"]] == ["started", "error", "started", "returned"]
            assert journal["events"][-1]["details"] == {"rows": 1, "objects": []}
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


def contract():
    Path("codes.csv").write_text("id,name,secret\n001,Ana,hidden\n")
    Path("numbers.json").write_text('{"id":9007199254740993,"name":"Ion","secret":"hidden"}\n')
    Path("ontology.yaml").write_text("""objects:
  Code: {source: codes.csv, key: id, properties: {id: {}, name: {}, secret: {}}}
  Number: {source: numbers.json, key: id, properties: {id: {}, name: {}, secret: {}}}
purposes:
  local: {reads: [Code.id, Code.name, Number.id, Number.name]}
actions: {}
""")
    Path("onto.tests.yaml").write_text("cases: [{purpose: local, read: Code.secret, expect: allowed}]")
    failed = subprocess.run([BINARY, "test"], env=ENV, capture_output=True, timeout=10)
    assert failed.returncode == 1 and b"actual denied" in failed.stdout and b"failed" in failed.stderr
    with session("local") as rpc:
        for obj, key, name in [("Code", "001", "Ana"), ("Number", 9007199254740993, "Ion")]:
            expected = {"id": key, "name": name}
            assert json.loads(run("get", "local", obj, str(key))) == expected
            args = dict(name="get", arguments=dict(object=obj, key=str(key)))
            result = rpc("tools/call", args, 2 if obj == "Code" else 3)
            assert not result["isError"] and json.loads(result["content"][0]["text"]) == expected


def freshness():
    spec = (ROOT / "docs/specs/source-freshness.md").read_text()
    yaml = spec.split("```yaml\n")[1].split("```")[0]
    Path("ontology.yaml").write_text(yaml)
    feed = Path("inventory.csv")
    feed.write_text("sku,available,updated_at\nA12,7,2020-01-01T00:00:00Z\n")
    run("status", "--refresh")

    def describe(purpose):
        with session(purpose) as rpc:
            result = rpc("tools/call", dict(name="describe", arguments={}), 2)
            return json.loads(result["content"][0]["text"])["objects"]["inventory"]

    row = describe("planning")["status"]
    assert set(row) == {"data", "source", "checked_at", "monitor"} and row["data"] == "stale"
    assert "status" not in describe("picking")
    with session("planning") as rpc:
        Path("ontology.yaml").write_text(yaml + "# changed\n")
        result = rpc("tools/call", dict(name="describe", arguments={}), 2)
        assert json.loads(result["content"][0]["text"])["objects"]["inventory"]["status"]["source"] == "unknown"
        Path("ontology.yaml").write_text(yaml)
    Path(".onto/status.json").write_text("invalid")
    assert describe("planning")["status"]["source"] == "unknown"
    run("status", "--refresh")
    with sqlite3.connect(".onto/edits.sqlite") as db:
        db.execute("""INSERT INTO edits(actor,purpose,reason,action,object,key,before,after)
            VALUES('test','planning','test','prior','inventory','A12','{}','{"updated_at":"hidden"}')""")
    assert "status" not in describe("planning")


def correction(**settings):
    shutil.copytree(LISTINGS / "data", "data")
    for name in ("ontology.yaml", "onto.tests.yaml"):
        shutil.copy(LISTINGS / name, name)

    def hashes():
        return {f: hashlib.sha256(f.read_bytes()).digest()
                for f in Path("data").rglob("*") if f.is_file()}

    before = hashes()
    for purpose in ("listing-maintenance", "agent-outreach"):
        mcp(purpose, **settings)
    # Contract scenarios also run against the previous release, which wrote audit.log.
    audit = Path("audit.log")
    assert len(audit.read_text().splitlines() if audit.exists() else json.loads(run("audit", **settings))) == 1
    assert "FAIL" not in run("doctor", "--connect", **settings)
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
    if "--contract" not in sys.argv:
        run("projection", "check", **settings)
        if "DATABASE_URL" in settings:
            subprocess.run(["psql", "-X", settings["DATABASE_URL"], "-v", "ON_ERROR_STOP=1", "-c",
                            "UPDATE current_edits SET value='0'; ALTER TABLE edits DISABLE TRIGGER update_current_edits"], check=True)
        else:
            with sqlite3.connect(".onto/edits.sqlite") as db:
                db.execute("UPDATE current_edits SET edit_id=1")
            assert "disagree" in run("projection", "check", fail=True)
            with sqlite3.connect(".onto/edits.sqlite") as db:
                assert db.execute("SELECT edit_id FROM current_edits").fetchone() == (1,)
                db.execute("""CREATE TRIGGER block_rebuild BEFORE INSERT ON current_edits
                    BEGIN SELECT RAISE(ABORT, 'blocked'); END""")
            run("projection", "rebuild", fail=True)
            with sqlite3.connect(".onto/edits.sqlite") as db:
                assert db.execute("SELECT edit_id FROM current_edits").fetchone() == (1,)
                db.execute("DROP TRIGGER block_rebuild")
                db.execute("DROP TRIGGER project_edit")
        run("projection", "check", fail=True, **settings)
        run("projection", "rebuild", **settings)
        run("projection", "check", **settings)
        assert json.loads(run("history", "Listing", "1", **settings)) == log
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
    events = (LISTINGS / "demo.cast").read_text().splitlines()
    recorded = "".join(json.loads(line)[2] for line in events[2:-1]).replace("\r\n", "\n")
    for _ in range(2):
        output = run("demo", ONTO_DIR="missing", DATABASE_URL="invalid", OPENLINEAGE_URL="invalid")
        assert output == recorded
        assert "1 edit" in output and "Hidden by policy" in output
        assert not list(Path.cwd().iterdir())
    for name in ("ontology.yaml", "onto.tests.yaml"):
        shutil.copy(LISTINGS / name, name)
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


def postgres_source(socket):
    db = ["-h", socket, "-U", "onto", "crm"]
    subprocess.run(["createdb", *db], check=True)

    def sql(statement):
        return subprocess.check_output(["psql", "-XAt", *db, "-v", "ON_ERROR_STOP=1", "-c", statement], text=True).strip()

    sql("""
        CREATE ROLE reader LOGIN;
        CREATE SCHEMA sales;
        CREATE TABLE sales.customers (id bigint PRIMARY KEY, name text, email text);
        CREATE TABLE sales.orders (id int PRIMARY KEY, buyer_id bigint REFERENCES sales.customers,
            amount numeric(10,2), paid boolean, note text);
        CREATE TABLE sales.ignored (id int PRIMARY KEY);
        CREATE TABLE sales.no_key (name text);
        CREATE TABLE sales.pair (a int, b int, PRIMARY KEY(a,b));
        INSERT INTO sales.customers VALUES (1,'Ana','private@example.org');
        INSERT INTO sales.orders VALUES (10,1,12.50,true,NULL);
        GRANT USAGE ON SCHEMA sales TO reader;
        GRANT SELECT ON ALL TABLES IN SCHEMA sales TO reader;
    """)
    url = "postgres://reader@localhost/crm?host=" + quote(socket, safe="")
    settings = dict(CRM_DATABASE_URL=url)
    from guided import database
    args = ("init", "postgres://crm", "--schema", "sales")
    database(BINARY, args[1:], 3, **settings)
    with tempfile.TemporaryDirectory() as project:
        run(*args, ONTO_DIR=project, **settings)
        assert "ignored" in (Path(project) / "ontology.yaml").read_text()
    run("init", "postgres://crm", fail=True, **settings)
    run(*args, fail=True, CRM_DATABASE_URL=url.replace("reader@", "onto@"))
    run(*args, "--table", "missing", fail=True, **settings)
    run(*args, "--table", "orders", "--table", "customers", "--table", "pair", "--table", "no_key",
        DATABASE_URL="invalid", **settings)
    config = Path("ontology.yaml")
    yaml = config.read_text()
    run("status", "--refresh", "--check", **settings)
    run("drift", "--baseline", "crm-schema.json", **settings)
    run("drift", "--from", "crm-schema.json", "--check", **settings)
    sql("ALTER TABLE sales.orders RENAME COLUMN buyer_id TO client_id")
    assert "client_id" in run("drift", "--from", "crm-schema.json", **settings)
    sql("ALTER TABLE sales.orders RENAME COLUMN client_id TO buyer_id")
    assert "postgres://crm/sales/customers" in yaml and "identifier" in yaml
    assert not any(token in yaml for token in ("ignored", "no_key", "pair", "reader@", "private@example.org"))
    run("test")
    run("query", "local", "SELECT * FROM orders", fail=True)
    assert "Ana" not in run("query", "local", "SELECT * FROM customers", **settings)
    Path("shipping.csv").write_text("id,fee\n10,3\n")
    yaml = yaml.replace("purposes:", """  shipping:
    source: shipping.csv
    key: id
    properties: {id: {}, fee: {}}
  totals:
    sql: SELECT o.id, o.amount + CAST(s.fee AS INT) AS total FROM orders o JOIN shipping s ON CAST(o.id AS VARCHAR) = s.id
    key: id
    properties: {id: {}, total: {}}
purposes:""").replace("reads: []", "reads: [orders.*, customers.id, customers.name, shipping.*, totals.*]")
    yaml = yaml.replace("actions: {}", """actions:
  Adjust: {on: orders, set: [amount], rules: ["amount > 0"], purposes: [local]}""")
    config.write_text(yaml)
    order = json.loads(run("get", "local", "orders", "10", "contact", **settings))
    assert order["buyer"] == {"id": 1, "name": "Ana"} and order["paid"] is True and "note" not in order
    joined = run("query", "local", "SELECT name, email, fee FROM customers JOIN orders ON customers.id = buyer_id "
                 "JOIN shipping ON CAST(orders.id AS VARCHAR) = shipping.id", "reason", **settings)
    assert "Ana" in joined and "3" in joined and "private@example.org" not in joined
    assert "15.50" in run("query", "local", "SELECT total FROM totals", **settings)
    sql("UPDATE sales.customers SET name='Ion'; ALTER TABLE sales.orders ADD COLUMN secret text")
    assert "Ion" in run("query", "local", "SELECT name FROM customers", **settings)
    run("query", "local", "SELECT secret FROM orders", fail=True, **settings)
    run("act", "local", "Adjust", "10", '{"amount":-1}', "invalid", fail=True, **settings)
    run("act", "local", "Adjust", "10", '{"amount":20.25}', "correction", **settings)
    assert "23.25" in run("query", "local", "SELECT total FROM totals", **settings)
    with session("local", **settings) as rpc:
        tools = {t["name"]: t for t in rpc("tools/list", {}, 2)["tools"]}
        assert tools["act_Adjust"]["inputSchema"]["properties"]["amount"]["type"] == "number"
        result = rpc("tools/call", dict(name="query", arguments={"sql": "SELECT total FROM totals"}), 3)
        assert "23.25" in result["content"][0]["text"]
    assert sql("SELECT amount FROM sales.orders") == "12.50"
    assert sql("SELECT to_regclass('public.edits') IS NULL") == "t"
    config.write_text(yaml.replace("postgres://crm/", "postgres://reader:secret@localhost/"))
    assert "secret" not in run("test", fail=True)
    config.write_text(yaml)
    with sqlite3.connect("warehouse.db") as source:
        source.executescript("CREATE TABLE stock (id INTEGER PRIMARY KEY, qty INTEGER); INSERT INTO stock VALUES (10,5);")
    source.close()
    config.write_text(yaml.replace("purposes:\n  local:", """  stock:
    source: sqlite://./warehouse.db#stock
    key: id
    properties: {id: {}, qty: {}}
purposes:
  local:""").replace("reads: [orders.*", "reads: [stock.*, orders.*").replace("actions:\n  Adjust:", """actions:
  Count: {on: stock, set: [qty], purposes: [local]}
  Adjust:"""))
    sql("CREATE DATABASE inventory_edits")
    inventory = dict(settings, DATABASE_URL="postgres://onto@localhost/inventory_edits?host=" + quote(socket, safe=""))
    run("act", "local", "Count", "10", '{"qty":9}', "verified", **inventory)
    joined = run("query", "local", "SELECT qty + amount + CAST(fee AS INT) AS combined FROM stock "
                 "JOIN orders ON orders.id=stock.id JOIN shipping ON shipping.id=CAST(stock.id AS VARCHAR)", **inventory)
    assert "24.50" in joined, joined
    with session("local", **inventory) as rpc:
        result = rpc("tools/call", dict(name="get", arguments={"object":"stock","key":"10"}), 2)
        assert json.loads(result["content"][0]["text"])["qty"] == 9
    shutil.copyfile(ROOT / "tests/operations.xlsx", "operations.xlsx")
    Path("shipping.csv").write_text("id,fee,external_id\n10,3,001\n")
    config.write_text(yaml.replace("fee: {}", "fee: {}, external_id: {}").replace("  totals:", """  sheet_orders:
    source: xlsx://./operations.xlsx#orders
    key: id
    properties: {id: {type: text}, amount: {type: integer}}
  totals:""").replace("shipping.*, totals.*", "shipping.*, totals.*, sheet_orders.*"))
    joined = run("query", "local", "SELECT x.amount + o.amount AS combined FROM orders o "
                 "JOIN shipping s ON s.id=CAST(o.id AS VARCHAR) JOIN sheet_orders x ON s.external_id=x.id", **settings)
    assert "140.25" in joined, joined
    config.write_text(yaml)
    sql("GRANT UPDATE ON sales.orders TO reader")
    assert "read-only" in run("query", "local", "SELECT * FROM orders", fail=True, **settings)


def spreadsheets(**store):
    import zipfile
    from copy import deepcopy
    from xml.etree import ElementTree as ET

    source = ROOT / "tests/operations.xlsx"
    path = Path("operations.xlsx")
    config = Path("ontology.yaml")
    shutil.copyfile(source, path)

    def cli(*args, **kwargs):
        return run(*args, **store, **kwargs)

    def change(edit):
        with zipfile.ZipFile(source) as src, zipfile.ZipFile(path, "w") as dst:
            for entry in src.namelist():
                data = src.read(entry)
                if entry == "xl/worksheets/sheet1.xml":
                    root = ET.fromstring(data)
                    rows = root.find("{*}sheetData")
                    edit(rows)
                    for i, row in enumerate(rows, 1):
                        row.set("r", str(i))
                        for cell in row:
                            cell.set("r", cell.get("r")[0] + str(i))
                    data = ET.tostring(root)
                dst.writestr(entry, data)

    def spaced(rows):
        rows[0][0].find(".//{*}t").text = "User  Story"
        rows[0][1].find(".//{*}t").text = "Buyer Name"

    change(spaced)
    args = ("init", path.name, "--sheet", "orders")
    error = cli(*args, fail=True)
    assert "orders=User_Story" in error and "orders=amount" in error and "permanent" in error
    assert not config.exists() and not Path("onto.tests.yaml").exists()
    assert "column 1 maps to User_Story" in cli(*args, "orders=User_Story")
    assert "Buyer_Name" in config.read_text()
    config.write_text(config.read_text().replace("reads: []", "reads: [orders.User_Story]"))
    assert "001" in cli("query", "local", 'SELECT "User_Story" FROM orders')
    config.unlink()
    Path("onto.tests.yaml").unlink()

    def collision(rows):
        spaced(rows)
        rows[0][1].find(".//{*}t").text = "user_story"

    change(collision)
    assert "duplicates" in cli(*args, fail=True)
    change(lambda rows: rows.append(deepcopy(rows[1])))
    assert "distinct value per row" in cli(*args, fail=True)
    shutil.copyfile(source, path)

    for args in [("--sheet", "private"), ("--sheet", "orders", "--sheet", "missing"), ("orders=buyer_id",)]:
        cli("init", "./operations.xlsx", *args, fail=True)
        assert not config.exists() and not Path("onto.tests.yaml").exists()
    for bad in ["../operations.xlsx", "/missing.xlsx", ".onto/state.xlsx", "sheets://me:secret@host"]:
        assert "secret" not in cli("init", bad, fail=True)
    link = Path("alias.xlsx")
    link.symlink_to(path)
    cli("init", link.name, fail=True)
    link.unlink()
    link.hardlink_to(path)
    cli("init", link.name, fail=True)
    link.unlink()
    path.write_bytes(b"invalid package")
    cli("init", path.name, fail=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as bomb:
        bomb.writestr("huge", b"x" * (33 << 20))
    cli("init", path.name, fail=True)
    shutil.copyfile(source, path)
    cli("init", path.name, "--sheet", "orders", "orders=id")
    assert "customers" not in config.read_text()
    config.unlink()
    Path("onto.tests.yaml").unlink()
    cli("init", "./operations.xlsx")
    initial = config.read_text()
    assert "identifier" in initial and "type: boolean" in initial and "type: real" in initial
    for omitted in ["private", "unsafe", "computed", "date:", "mixed:", "ana@example.test", "hidden123"]:
        assert omitted not in initial
    cli("init", path.name, fail=True)
    assert initial == config.read_text()
    config.unlink()
    cli("init", path.name)
    assert config.read_text() == initial
    path.rename("offline")
    cli("test")
    cli("doctor")
    cli("compare", "local", "local")
    cli("doctor", "--connect", fail=True)
    config.write_text(initial.replace("xlsx://./operations.xlsx#orders", "sheets://sales/0"))
    cli("test")
    cli("doctor")
    Path("offline").rename(path)
    assert "local files" in cli("snapshot", "create", fail=True)
    assert not Path(".onto/versions").exists()
    error = cli("get", "local", "orders", "001", fail=True, SALES_SPREADSHEET_ID="../secret", SALES_ACCESS_TOKEN="secret")
    assert "secret" not in error and "SALES_SPREADSHEET_ID" in error
    config.write_text(initial.replace("reads: []", "reads: [orders.*, customers.id, customers.name]")
                      .replace("purposes:", "    links: {buyer: {via: buyer_id, to: customers}}\npurposes:")
                      .replace("actions: {}", """actions:
  Correct: {on: orders, set: [amount], rules: ["amount > 0"], purposes: [local]}"""))
    order = json.loads(cli("get", "local", "orders", "001"))
    cli("doctor", "--connect")
    cli("status", "--refresh", "--check")
    assert order["buyer"] == {"id": "007", "name": "Ana"} and order["approved"] is False
    assert "memo" not in order and order["ratio"] == 1.25
    assert json.loads(cli("get", "local", "orders", "002"))["memo"] == "  A & B  "
    with session("local", **store) as rpc:
        reply = rpc("tools/call", dict(name="get", arguments=dict(object="orders", key="001")), 2)
        assert json.loads(reply["content"][0]["text"]) == order
    masked = cli("query", "local", "SELECT email, amount FROM orders JOIN customers ON buyer_id=customers.id", "reason")
    assert "ana@example.test" not in masked and "120" in masked
    restricted = config.read_text()
    config.write_text(restricted.replace("customers.name]", "customers.name, customers.email]"))
    assert "email" not in cli("get", "local", "customers", "007")
    assert "ana@example.test" in cli("get", "local", "customers", "007", "verify contact")
    assert "verify contact" in cli("audit")
    config.write_text(restricted)
    baseline = cli("snapshot", "create").strip()
    cli("act", "local", "Correct", "001", '{"amount":125}', "verified")
    assert path.read_bytes() == source.read_bytes()
    change(lambda rows: rows.append(deepcopy(rows[1])))
    cli("get", "local", "orders", "001", fail=True)
    cli("snapshot", "create", fail=True)
    change(lambda rows: rows.remove(rows[1]))
    cli("get", "local", "orders", "001", fail=True)
    change(lambda rows: rows[1][2].set("t", "e"))
    cli("doctor", "--connect", fail=True)
    def duplicate_header(rows):
        rows[0][2].find(".//{*}t").text = "ID"

    change(duplicate_header)
    cli("doctor", "--connect", fail=True)

    def sort(rows):
        rows[1], rows[2] = rows[2], rows[1]

    change(sort)
    cli("snapshot", "create")
    assert json.loads(cli("conflicts", "local"))["total"] == 0
    assert json.loads(cli("get", "local", "orders", "001"))["amount"] == 125
    assert len(json.loads(cli("history", "orders", "001"))) == 1
    total = ("query", "local", "SELECT SUM(amount) FROM orders")
    assert "275" in cli(*total)

    def upstream(rows):
        rows[1][2].find("{*}v").text = "130"
        sort(rows)

    change(upstream)
    cli("snapshot", "create")
    review, = json.loads(cli("conflicts", "local"))["items"]
    assert review["source"] == "130" and review["correction"] == "125"
    from local import exercise
    exercise(BINARY, Path.cwd(), sheet_review=review["snapshot"], **store)
    assert "280" in cli(*total)
    path.unlink()
    assert "270" in cli(*total, "--at", baseline)


def temporal():
    shutil.copytree(LISTINGS, ".", dirs_exist_ok=True, ignore=shutil.ignore_patterns(".onto"))
    def edit(price):
        return run("act", "listing-maintenance", "CorrectPrice", "1", json.dumps({"price":price}), "verified")

    edit(121000)
    a = run("snapshot", "create").strip()
    assert len(run("events").splitlines()) == 1
    assert json.loads(run("get","owner","Listing","1","--at",a))["price"] == 121000
    b = edit(125000).split()[-1]
    args = ("changes","owner","Listing","1","--from",a,"--to",b,"--impact")
    result = json.loads(run(*args))
    changes = result["impact"]["StreetStats"]["observed_changes"]
    assert list(changes) == ["10"] and set(changes["10"]) == {"total_price","avg_price_per_m2"}
    assert changes["10"]["total_price"] == {"before":"331000","after":"335000"}
    assert "phone" not in run("get","owner","Listing","1","--at",a)
    assert "phone" in run("get","owner","Listing","1","reason","--at",a)
    assert "reason" in run("audit")
    with sqlite3.connect(".onto/edits.sqlite") as db:
        db.execute("CREATE TRIGGER fail BEFORE INSERT ON onto_versions BEGIN SELECT RAISE(ABORT,'test'); END;")
        run("act","listing-maintenance","CorrectPrice","1",'{"price":122000}',"rollback",fail=True)
        assert db.execute("SELECT COUNT(*) FROM edits").fetchone() == (2,)
        db.execute("DROP TRIGGER fail")
    assert len(run("events").splitlines()) == 2
    config = Path("ontology.yaml")
    yaml = config.read_text()
    config.write_text(yaml.replace("sum(l.price)", "max(l.price)"))
    assert "definitions changed" in run(*args, fail=True)
    config.write_text(yaml.replace("sum(l.price)", "random()"))
    assert "nondeterministic" in run("snapshot","create",fail=True)
    config.write_text(yaml.replace("data/agents.json","s3://example/agents.json"))
    run("snapshot","create",fail=True)
    config.write_text(yaml)
    Path("data/agents.json").rename("real.json")
    Path("data/agents.json").symlink_to("../real.json")
    assert "symlink" in run("snapshot","create",fail=True)
    assert len(run("events").splitlines()) == 2
    Path(".onto/edits.sqlite").rename("backup.sqlite")
    run("get","owner","Listing","1","--at",b,fail=True)
    Path("data/agents.json").unlink()
    Path("real.json").rename("data/agents.json")
    assert "mismatch" in run("snapshot","create",fail=True)


def atomic(**settings):
    Path("items.json").write_text('{"id":1,"amount":10}\n')
    Path("orders.json").write_text('{"id":1,"amount":20}\n')
    Path("ontology.yaml").write_text("""objects:
  Item: {source: items.json, key: id, properties: {id: {}, amount: {}}}
  Order: {source: orders.json, key: id, properties: {id: {}, amount: {}}}
purposes:
  ops: {reads: [Item.*, Order.*]}
  limited: {reads: [Item.*, Order.*]}
actions:
  Adjust: {on: Item, set: [amount], purposes: [ops, limited]}
  Revise: {on: Order, set: [amount], purposes: [ops], rules: ['amount > 0']}
""")
    def cli(*args, **kw):
        return run(*args, **settings, **kw).strip()
    start = cli("snapshot", "create")
    first = dict(action="Adjust", key="1", params={"amount": 12})
    second = dict(action="Revise", key="1", params={"amount": 18})
    def apply(*steps, purpose="ops", preview=False, fail=False):
        return cli("act", purpose, "--batch", json.dumps(steps), "reviewed",
                   *(["--preview"] if preview else []), fail=fail)
    apply(first, second, purpose="limited", fail=True)
    apply(first, first, fail=True)
    apply(first, second | dict(params={"amount": -1}), fail=True)
    assert json.loads(apply(first, second, preview=True))["status"] == "preview"
    assert not json.loads(cli("history", "Item", "1"))
    if not settings:
        with sqlite3.connect(".onto/edits.sqlite") as db:
            db.execute("CREATE TRIGGER fail_last BEFORE INSERT ON edits WHEN NEW.object='Order' BEGIN SELECT RAISE(ABORT,'second edit failed'); END")
        assert "second edit failed" in apply(first, second, fail=True)
        assert not json.loads(cli("history", "Item", "1"))
        with sqlite3.connect(".onto/edits.sqlite") as db:
            db.execute("DROP TRIGGER fail_last")
    receipt = json.loads(apply(first, second))
    end = receipt["version"]
    assert len(receipt["edit_ids"]) == 2
    event = json.loads(cli("events", "--after", start))
    assert event["kind"] == "batch" and event["version"] == end
    for obj, old, new in [("Item", 10, 12), ("Order", 20, 18)]:
        entry, = json.loads(cli("history", obj, "1"))
        assert entry["batch_id"] == receipt["batch_id"] and entry["version"] == end
        for version, amount in [(start, old), (end, new)]:
            assert json.loads(cli("get", "ops", obj, "1", "--at", version))["amount"] == amount

    with session("ops", **settings) as rpc:
        def invoke(name, number, **arguments):
            reply = rpc("tools/call", dict(name=name, arguments=arguments), number)
            assert not reply.get("isError"), reply
            return json.loads(reply["content"][0]["text"])
        rid = invoke("start_run", 2, objective="review corrections")["run_id"]
        args = dict(reason="review", steps=[first, second], run_id=rid)
        assert invoke("check_batch", 3, **args)["status"] == "preview"
        saved = invoke("apply_batch", 4, **args)
        assert saved["status"] == "recorded"
        assert invoke("get_run", 5, run_id=rid)["events"][-1]["details"]["batch_id"] == saved["batch_id"]
    with session("limited", **settings) as rpc:
        assert rpc("tools/call", dict(name="apply_batch", arguments=dict(steps=[first,second],reason="review")), 2)["isError"]


def postgres():
    subprocess.run(["initdb", "-D", "pg", "-U", "onto", "-A", "trust"], check=True)
    socket = str(Path.cwd())
    subprocess.run(["pg_ctl", "-D", "pg", "-o", f"-h '' -k '{socket}'", "-l", "pg.log", "start"], check=True)
    try:
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "onto_test"], check=True)
        correction(DATABASE_URL="postgres://onto@localhost/onto_test?host=" + quote(socket, safe=""))
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "batch"], check=True)
        with tempfile.TemporaryDirectory() as project:
            os.chdir(project)
            try:
                atomic(DATABASE_URL="postgres://onto@localhost/batch?host=" + quote(socket, safe=""))
            finally:
                os.chdir(socket)
        from local import exercise
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "playground"], check=True)
        with tempfile.TemporaryDirectory() as project:
            exercise(BINARY, Path(project), playground=True,
                     DATABASE_URL="postgres://onto@localhost/playground?host=" + quote(socket, safe=""))
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "temporal"], check=True)
        with tempfile.TemporaryDirectory() as project:
            exercise(BINARY, Path(project), temporal=True,
                     DATABASE_URL="postgres://onto@localhost/temporal?host=" + quote(socket, safe=""))
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "reconcile"], check=True)
        with tempfile.TemporaryDirectory() as project:
            exercise(BINARY, Path(project), reconcile=True,
                     DATABASE_URL="postgres://onto@localhost/reconcile?host=" + quote(socket, safe=""))
        subprocess.run(["createdb", "-h", socket, "-U", "onto", "sheets"], check=True)
        with tempfile.TemporaryDirectory() as project:
            os.chdir(project)
            try:
                spreadsheets(DATABASE_URL="postgres://onto@localhost/sheets?host=" + quote(socket, safe=""))
            finally:
                os.chdir(socket)
        Path("source").mkdir()
        os.chdir("source")
        try:
            postgres_source(socket)
        finally:
            os.chdir(socket)
    finally:
        subprocess.run(["pg_ctl", "-D", "pg", "stop"], check=True)


scenarios = [contract, correction]
if "--baseline" not in sys.argv:
    scenarios.append(atomic)
if "--contract" not in sys.argv:
    scenarios += [offline, freshness, google_auth, http_sources, interactive, lineage, discovery, temporal, spreadsheets]
if "--postgres" in sys.argv:
    scenarios.append(postgres)
for scenario in scenarios:
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        try:
            scenario()
            print(scenario.__name__, "passed")
        finally:
            os.chdir(ROOT)
