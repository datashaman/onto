"""Run the test-only CLI against a private, disposable HTTPS provider."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, quote, urlsplit

from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
command = [binary, "--ignored", "--exact", "rest::tests::fixture_cli", "--nocapture", "--quiet"]
endpoint = "https://fixture.onto.test/orders"
calls = []
mode = "cursor"
orders = [dict(id="001", buyer_id="007", amount=120), dict(id="002", buyer_id="007", amount=150)]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        url = urlsplit(self.path)
        params = parse_qs(url.query)
        calls.append((self.path, self.headers.get("Authorization"), self.headers.get("X-API-Key")))
        assert url.path == "/orders"
        index = int(params.get("offset", [int("after" in params)])[0])
        status = 200
        data = dict(data=orders[index:index + 1], next_cursor=None if index else "p+2")
        if mode == "slow":
            time.sleep(0.6)
            return
        if mode == "memory":
            data["padding"] = "x" * (2 << 20)
        if mode == "next":
            data["next_cursor"] = None if index else "/orders?after=p%2B2"
        if mode == "badlink":
            data["next_cursor"] = "https://other.invalid/orders?after=secret"
        if mode == "loop":
            data["next_cursor"] = "p+2"
        if mode == "many" or (mode == "aggregate" and len(calls) > 2):
            data = dict(data=[dict(id=str(len(calls)))], next_cursor=str(len(calls)))
        if mode == "duplicate" and index:
            data["data"] = [dict(orders[1], id="001")]
        if mode == "drift":
            data["data"] = [dict(orders[index], amount="secret")]
        if mode == "missing":
            del data["next_cursor"]
        if mode == "single":
            data = orders
        if mode == "empty":
            data = dict(data=[], next_cursor=None)
        if mode == "rows":
            data = dict(data=[{}] * 10001, next_cursor=None)
        if mode == "fail" and index:
            status = 503
        if isinstance(mode, int):
            status = mode
        body = json.dumps(data if status == 200 else "secret").encode()
        if mode == "invalid":
            body = b'{"data":[],"data":[],"next_cursor":null}'
        self.send_response(status)
        if status == 302:
            self.send_header("Location", "/redirect")
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(17 << 20 if mode == "bytes" else len(body) + int(mode == "truncated")))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            pass


def run(*args, fail=False, **settings):
    result = subprocess.run(command, env=env | settings | {"ONTO_TEST_ARGS": json.dumps(args)},
                            text=True, capture_output=True, timeout=25)
    text = result.stdout + result.stderr
    assert "secret" not in text and "fixture.onto.test" not in text and "panicked" not in text, text
    assert (result.returncode != 0) == fail, (args, text)
    return text


def exercise(project):
    global mode
    init = ("init", endpoint, "--alias", "shop")
    cursor = ("--items", "data", "--cursor", "after", "next_cursor")
    config = Path("ontology.yaml")
    run(*init, *cursor, SHOP_HTTP_URL=endpoint + "2", fail=True)
    run(*init, *cursor, SHOP_ACCESS_TOKEN="", fail=True)
    run(*init, *cursor, ONTO_TEST_CA=str(project / "wrong-cert"), fail=True)
    assert not calls
    mounted = project / "token"
    mounted.write_text("secret\n")
    mounted.chmod(0o600)
    env.pop("SHOP_ACCESS_TOKEN")
    env["SHOP_HTTP_ACCESS_TOKEN_FILE"] = str(mounted)
    for mode, options, count, auth in [
        ("single", ["--auth", "none"], 1, (None, None)),
        ("next", ["--auth", "api_key", "--items", "data", "--next", "next_cursor", "after"], 2, (None, "secret")),
        ("offset", ["--items", "data", "--offset", "offset", "limit", "1"], 3, ("Bearer secret", None)),
    ]:
        calls.clear()
        run(*init, *options, "orders=id")
        assert len(calls) == count and all(c[1:] == auth for c in calls), calls
        config.unlink()
        Path("onto.tests.yaml").unlink()
    env.pop("SHOP_HTTP_ACCESS_TOKEN_FILE")
    env["SHOP_HTTP_ACCESS_TOKEN_COMMAND"] = json.dumps(["/bin/echo", "invalid-secret"])
    calls.clear()
    run(*init, *cursor, fail=True)
    assert not calls
    env["SHOP_HTTP_ACCESS_TOKEN_COMMAND"] = json.dumps([
        "/bin/echo", json.dumps({"access_token": "secret", "expires_in": 300})])
    for mode in ["bytes", "badlink", "missing", "rows", "invalid", "loop", "many", "duplicate", "truncated", "fail", 302, 401, 403, 429]:
        calls.clear()
        run(*init, *(["--items", "data", "--next", "next_cursor", "after"] if mode == "badlink" else cursor), fail=True)
        assert not config.exists() and not Path("onto.tests.yaml").exists()
        assert len(calls) == (10 if mode == "many" else 2 if mode in ("loop", "duplicate", "fail") else 1), (mode, calls)
    calls.clear()
    mode = "cursor"
    run(*init, *cursor)
    assert [c[0] for c in calls] == ["/orders", "/orders?after=p%2B2"]
    yaml = config.read_text()
    assert "rest://shop" in yaml and "secret" not in yaml and "fixture.onto.test" not in yaml
    calls.clear()
    run("test", SHOP_ACCESS_TOKEN="")
    run("doctor", SHOP_HTTP_URL="")
    run("compare", "local", "local")
    run("explain", "local", "orders.id")
    run("diff", "--from", "ontology.yaml")
    run("serve", fail=True)
    run("snapshot", "create", fail=True)
    assert not calls and not Path(".onto/versions").exists()
    assert "2 requests" in run("doctor", "--connect")
    run("drift", "--baseline", "http-schema.json")
    run("drift", "--from", "http-schema.json", "--check")
    mode = "fail"
    run("drift", "--json", fail=True)
    mode = "cursor"
    assert not Path(".onto").exists()
    for mode, expected in [(401, "auth_required"), (403, "forbidden"), (429, "unavailable"), ("fail", "unavailable"), ("cursor", "reachable")]:
        calls.clear()
        assert expected in run("status", "--refresh", "--json")
        count = len(calls)
        assert count == (1 if isinstance(mode, int) else 2)
        assert expected in run("status", "--json") and len(calls) == count
    assert "unknown" in run("status", "--json", SHOP_HTTP_URL=endpoint+"2")
    Path("customers.csv").write_text("id,name,email\n007,Ana,ana@example.test\n")
    config.write_text(yaml.replace("    http:", "    http:\n      cache_seconds: 30")
                      .replace("purposes:", """    links: {buyer: {via: buyer_id, to: customers}}
  customers:
    source: customers.csv
    key: id
    properties: {id: {}, name: {}, email: {tags: [identifier]}}
purposes:""").replace("reads: []", "reads: [orders.*, customers.id, customers.name]")
                      .replace("actions: {}", """actions:
  Correct: {on: orders, set: [amount], rules: ["amount > 0"], purposes: [local]}"""))
    get = ("get", "local", "orders", "001")
    calls.clear()
    reply = run(*get)
    assert "Ana" in reply and "ana@example" not in reply and len(calls) == 2
    for mode in ["drift", "fail", "duplicate"]:
        run(*get, fail=True)
    mode = "cursor"
    wrapper = project / "onto"
    wrapper.write_text(f'#!/bin/sh\nexec "{binary}" --ignored --exact rest::tests::fixture_cli --nocapture --quiet >/dev/null\n')
    wrapper.chmod(0o700)
    saved = config.read_text()
    shutil.copy(ROOT / "tests/operations.xlsx", project)
    projection = """  projection:
    source: rest://shop
    http: {auth: bearer, items: data, cursor: {param: after, next: next_cursor}, cache_seconds: 30}
    key: id
    properties: {id: {type: text}}
  workbook:
    source: xlsx://./operations.xlsx#orders
    key: id
    properties: {id: {type: text}}
"""
    joined = saved.replace("purposes:", projection + "purposes:", 1).replace("orders.*,", "orders.*, projection.id, workbook.id,")
    config.write_text(joined.replace("    links: {buyer: {via: buyer_id, to: customers}}", "").replace("customers", "buyers"))
    Path("buyers.csv").write_bytes(Path("customers.csv").read_bytes())
    calls.clear()
    report = run("discover", "--links")
    assert "orders.buyer_id → buyers.id" in report and "2 of 2" in report and len(calls) == 2, report
    mode = "fail"
    assert "→" not in run("discover", "--links", fail=True)
    mode = "cursor"
    config.write_text(joined.replace("    links:", """    quality:
      check_every: 15m
      rules:
        buyer_present: {link: buyer, exists: true}
        valid_amount: {field: amount, min: 1}
    links:"""))
    for mode, verdict in [("fail", "unknown"), ("cursor", "pass")]:
        calls.clear()
        report = run("status", "--refresh", "--json")
        assert len(calls) == 2
        assert f'"valid_amount":{{"state":"{verdict}"' in report, report
        assert f'"buyer_present":{{"state":"{verdict}"' in report, report
    config.write_text(joined.replace("orders.*,", "orders.*, Customer.*,") + """
reconciliation:
  Customer:
    sources: [orders, projection]
    match: [{fields: [id]}]
    fields: [amount]
    reviewers: [local]
""")
    for mode in ("fail", "cursor"):
        calls.clear()
        result = run("reconcile", "local", "Customer", "--json", fail=mode == "fail")
        assert len(calls) == 2 and ('"proposed":2' in result) == (mode == "cursor"), result
    config.write_text(joined)
    calls.clear()
    run("status", "--refresh", "--check")
    assert len(calls) == 2
    calls.clear()
    sql = ("SELECT email, name, amount FROM orders o JOIN customers c ON o.buyer_id=c.id "
           "JOIN projection p ON o.id=p.id JOIN workbook w ON o.id=w.id")
    result = run("query", "local", sql, "verified")
    assert "ana@example" not in result and "Ana" in result and len(calls) == 2, result
    config.write_text(joined.replace("rest://shop", "rest://alias", 1))
    calls.clear()
    mode = "aggregate"
    assert "request limit" in run("query", "local", sql, fail=True, ALIAS_HTTP_URL=endpoint,
                                  ALIAS_ACCESS_TOKEN="secret") and len(calls) == 10
    mode = "cursor"
    config.write_text(saved.replace("cache_seconds: 30", "cache_seconds: 1").replace("customers.name]", "customers.name, customers.email]"))
    calls.clear()
    with serve(wrapper, project, "local", ONTO_TEST_ARGS='["serve","--local"]', **env) as (url, token, _, _):
        def rpc(session=None, name=None, **args):
            conn = HTTPConnection(urlsplit(url).netloc, timeout=10)
            headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
            if session:
                headers["Mcp-Session-Id"] = session
            payload = dict(id=1, jsonrpc="2.0", method="tools/call" if name else "initialize",
                           params=dict(name=name, arguments=args) if name else {})
            conn.request("POST", "/mcp", json.dumps(payload), headers)
            response = conn.getresponse()
            body = response.read()
            conn.close()
            assert response.status == 200 and b"secret" not in body and (args.get("justification") or b"ana@example" not in body), body
            return json.loads(body)["result"] if name else response.headers["Mcp-Session-Id"]

        sid = rpc()

        def read(session):
            return rpc(session, "get", object="orders", key="001")

        with ThreadPoolExecutor() as pool:
            assert all("Ana" in str(r) for r in pool.map(read, [sid, rpc()]))
        assert "Ana" in str(read(sid)) and len(calls) == 2, calls
        assert "ana@example" in str(rpc(sid, "get", object="customers", key="007", justification="contact"))
        assert "contact" in run("audit") and len(calls) == 2
        time.sleep(1.1)
        assert "Ana" in str(read(sid)) and len(calls) == 4
        draft = rpc(sid, "preview_Correct", key="001", amount=125, reason="verified")["structuredContent"]
        assert "preview_id" in draft, (draft, calls)
        orders[0]["amount"] = 130
        result = rpc(sid, "confirm_Correct", preview_id=draft["preview_id"])
        assert result["structuredContent"]["status"] == "conflict" and len(calls) == 8, result
        orders[0]["amount"] = 120
        assert "Ana" in str(read(sid))
        mode = "fail"
        rpc(sid, "preview_Correct", key="001", amount=125, reason="verified")
        assert read(sid)["isError"] and len(calls) == 14, calls
        mode = 429
        assert read(sid)["isError"] and read(sid)["isError"] and len(calls) == 15
        mode = "cursor"
    with serve(wrapper, project, "local", ONTO_TEST_ARGS='["serve","--local"]',
               ONTO_QUERY_TIMEOUT_MS="300", ONTO_QUERY_MEMORY_MIB="16", **env) as (url, token, _, _):
        sid = rpc()
        for mode, limit in [("memory", "memory"), ("slow", "deadline")]:
            result = read(sid)
            assert result["_meta"]["onto/limit"] == limit, result
    mode = "cursor"
    config.write_text(saved)
    if "--browser" in sys.argv:
        config.write_text(saved.replace("reads: [orders.*, customers.id, customers.name]", "reads: []"))
        calls.clear()
        with serve(wrapper, project, author=True, ONTO_TEST_ARGS='["author"]') as (url, token, _, _):
            subprocess.run(["node", ROOT / "tests/author.cjs", url, project / "export.yaml", "rest"],
                           input=token, text=True, check=True, timeout=60)
        assert not calls
        Path("export.yaml").replace(config)
        calls.clear()
        with serve(wrapper, project, "local", ONTO_TEST_ARGS='["serve","--local"]', **env) as (url, token, _, _):
            subprocess.run(["node", ROOT / "tests/explorer.cjs", "sheet", url], input=token, text=True, check=True, timeout=60)
        assert len(calls) == 2, calls

    calls.clear()
    with serve(wrapper, project, "local", ONTO_TEST_ARGS='["serve","--local"]', **env) as (url, token, _, _):
        sid = rpc()
        assert "120" in str(read(sid))
        run("act", "local", "Correct", "001", '{"amount":125}', "verified")
        assert "125" in str(read(sid)) and len(calls) == 4, calls
    assert "275" in run("query", "local", "SELECT SUM(amount) FROM orders")
    assert sum(row["amount"] for row in orders) == 270
    if "--postgres" in sys.argv:
        subprocess.run(["initdb", "-D", "pg", "-U", "onto", "-A", "trust"], check=True, stdout=subprocess.DEVNULL)
        subprocess.run(["pg_ctl", "-D", "pg", "-o", f"-h '' -k '{project}'", "-l", "pg.log", "start"], check=True)
        try:
            db = "postgres://onto@localhost/postgres?host=" + quote(str(project), safe="")
            subprocess.run(["psql", "-X", db, "-c", "CREATE TABLE buyers AS SELECT '007' AS id; "
                            "CREATE ROLE reader LOGIN; GRANT SELECT ON buyers TO reader"], check=True)
            config.write_text(joined.replace("purposes:", """  buyers:
    source: postgres://crm/public/buyers
    key: id
    properties: {id: {}}
purposes:""", 1).replace("projection.id,", "buyers.id, projection.id,"))
            subprocess.run(["createdb", "-h", project, "-U", "onto", "onto_test"], check=True)
            settings = dict(TEST_DATABASE_URL=db.replace("/postgres?", "/onto_test?"), CRM_DATABASE_URL=db.replace("onto@", "reader@"))
            assert "Ana" in run("query", "local", sql + " JOIN buyers b ON b.id=c.id", **settings)
            run("act", "local", "Correct", "001", '{"amount":125}', "verified", **settings)
            assert "275" in run("query", "local", "SELECT SUM(amount) FROM orders", **settings)
        finally:
            subprocess.run(["pg_ctl", "-D", "pg", "stop"], check=True)
            config.write_text(saved)
    mode = "empty"
    assert "125" not in run("query", "local", "SELECT * FROM orders")
    mode = "cursor"


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    generate = ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-keyout", "key", "-out", "cert", "-subj", "/CN=fixture.onto.test",
                    "-addext", "subjectAltName=DNS:fixture.onto.test", "-addext", "basicConstraints=critical,CA:FALSE"]
    subprocess.run(generate, check=True, stderr=subprocess.PIPE)
    Path("cert").rename("wrong-cert")
    subprocess.run(generate, check=True, stderr=subprocess.PIPE)
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain("cert", "key")
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(ONTO_TEST_TLS_PORT=str(server.server_port), ONTO_TEST_CA=str(Path("cert").resolve()),
                   SHOP_HTTP_URL=endpoint, SHOP_ACCESS_TOKEN="secret", SHOP_API_KEY="secret")
        exercise(Path(tmp))
        server.shutdown()
