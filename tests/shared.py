"""Black-box checks for onto serve. Requires OpenSSL and PostgreSQL tools on PATH."""

from contextlib import contextmanager
from uuid import UUID, uuid4
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import http.client
import json
import os
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs

ROOT = Path(__file__).resolve().parents[1]
SPECS = ROOT / "docs" / "specs"
BIN: Path
RESOURCE = "https://onto.example.com/mcp"
pause = threading.Barrier(3)
resume = threading.Event()
invalid = set()


class Issuer(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path in ("/approvals", "/mcp"):
            conn = http.client.HTTPConnection("127.0.0.1", listen, timeout=15)
            conn.request(
                self.command,
                self.path,
                self.rfile.read(int(self.headers.get("Content-Length", 0))),
                {k: self.headers[k] for k in ("Authorization", "Content-Type", "Mcp-Session-Id") if k in self.headers},
            )
            response = conn.getresponse()
            body = response.read()
            self.send_response(response.status)
            for key in ("Onto-Request-Id", "Mcp-Session-Id", "Content-Type", "WWW-Authenticate"):
                if key in response.headers:
                    self.send_header(key, response.headers[key])
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.command != "POST":
            return self.send_error(404)
        assert self.headers["Authorization"] == "Basic YXBwOnNlY3JldA=="
        token = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())["token"][0]
        if token == "offline":
            self.send_error(503)
            return
        if token == "paused":
            pause.wait(5)
            assert resume.wait(10)
        data = dict(
            iss=issuer,
            client_id="sales-bot",
            active=token not in invalid,
            scope="onto:use",
            aud=RESOURCE,
            exp=int(time.time()) + 300,
            sub=token,
        )
        if token == "paused":
            data["sub"] = "alice"
        if token in ("priya", "sam", "alice-review", "lee", "priya-use"):
            data.update(
                sub=token.split("-")[0],
                client_id="review-cli",
                scope="onto:use" if token == "priya-use" else "onto:use onto:review",
            )
        if token == "expired":
            data["exp"] = 0
        if token == "wrong":
            data["aud"] = issuer
        if token == "limited":
            data["scope"] = "read"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(json.dumps(data))))
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    do_GET = do_DELETE = do_POST


def certs():
    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, stderr=subprocess.DEVNULL)

    openssl(
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=Test CA",
        "-keyout",
        "ca.key",
        "-out",
        "ca.crt",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
    )
    openssl(
        "req",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=localhost",
        "-keyout",
        "server.key",
        "-out",
        "server.csr",
    )
    Path("ext").write_text("subjectAltName=DNS:localhost\n")
    for days, name in [("1", "server.crt"), ("0", "expired.crt")]:
        openssl(
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            days,
            "-out",
            name,
            "-extfile",
            "ext",
        )
    os.chmod("server.key", 0o600)


def sql(stmt, db="crm"):
    return subprocess.check_output(
        [
            "psql",
            "-XAt",
            "-h",
            os.getcwd(),
            "-U",
            "onto",
            "-p",
            str(port),
            "-d",
            db,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            stmt,
        ],
        text=True,
    ).strip()


proxy_tls = None


def request(token, sid=None, method="initialize", params=None, status=200, *, full=False, workspace=None):
    if proxy_tls:
        c = http.client.HTTPSConnection(issuer.removeprefix("https://"), context=proxy_tls, timeout=30)
    else:
        c = http.client.HTTPConnection("127.0.0.1", listen, timeout=15)
    headers = {"Content-Type": "application/json"}
    if workspace:
        headers["Onto-Workspace"] = workspace
    if token:
        headers["Authorization"] = "Bearer " + token
    if sid:
        headers["Mcp-Session-Id"] = sid
    payload = dict(id=1, jsonrpc="2.0", method=method, params=params or {})
    if method == "initialize":
        payload["params"] = dict(
            protocolVersion="2025-11-25", capabilities={}, clientInfo=dict(name="tests", version="1")
        )
    if method.startswith("notifications/"):
        del payload["id"]
    body = json.dumps(payload)
    if status == "duplicate":
        body = body.replace('"amount":', '"amount": 999, "amount":')
        status = 400
    c.request("POST", "/mcp", body, headers)
    r = c.getresponse()
    if status == "drop":
        assert r.status == 200
        r.close()
        c.close()
        return
    request_id = str(UUID(r.headers["Onto-Request-Id"]))
    body = r.read()
    if status == "denied":
        assert r.status == 200 and json.loads(body)["result"]["isError"], body
        return
    assert r.status == status, (method, status, r.status, body)
    if status == 429:
        assert r.headers["Retry-After"] == "1"
    if status == 401:
        assert "resource_metadata" in r.headers["WWW-Authenticate"]
    if status != 200:
        return
    if method == "initialize":
        new_sid = r.headers["Mcp-Session-Id"]
        if full:
            return new_sid, json.loads(body)["result"]["serverInfo"]
        request(token, new_sid, "notifications/initialized", status=202, workspace=workspace)
        return new_sid
    result = json.loads(body)["result"]
    if full:
        return result, request_id
    if method == "tools/list":
        return result["tools"]
    return result["content"][0]["text"]


def call(token, sid, name, status=200, **args):
    return request(token, sid, "tools/call", dict(name=name, arguments=args), status)


def read(user, sid, key="42"):
    result, _ = request(
        user, sid, "tools/call", dict(name="get", arguments=dict(object="Order", key=key)), full=True
    )
    return json.loads(result["content"][0]["text"]), str(UUID(result["_meta"]["onto/recordVersion"]))


def intent(version, amount=125, key="42"):
    return dict(key=key, reason="verified", amount=amount, expected_version=version, idempotency_key=str(uuid4()))


def send(user, sid, args, name="act_CorrectAmount", status=200):
    reply = request(user, sid, "tools/call", dict(name=name, arguments=args), status, full=True)
    if status != 200:
        return
    result, request_id = reply
    data = result["structuredContent"]
    assert json.loads(result["content"][0]["text"]) == data
    assert result["isError"] == (data["status"] in ("conflict", "unavailable", "idempotency_mismatch"))
    if result["isError"]:
        assert list(data) == ["status"]
    return data, request_id


def inspect_report(aid):
    import hashlib

    sql("""CREATE ROLE inspector LOGIN;
        GRANT SELECT ON onto_approvals,onto_audit TO inspector;
        INSERT INTO onto_approvals(id,dataset,tenant,generation,retry,proposal,expires_at)
        SELECT 'fixture-'||t, 'refunds', t, generation, 'fixture-'||t, proposal, now()-interval '1 hour'
        FROM onto_approvals CROSS JOIN (VALUES ('north'),('south')) AS tenants(t)
        WHERE status='pending_reconciliation' AND dataset='refunds';
        INSERT INTO onto_audit(context,operation,outcome,identifiers)
        SELECT '{"dataset":"refunds","tenant":"north","subject":"private-subject"}','<script>','test','{}'
        FROM generate_series(1,101);
        INSERT INTO onto_audit(context,operation,outcome,identifiers) VALUES
        ('{"dataset":"refunds","tenant":"south"}','wrong-tenant','test','{}'),
        ('{"dataset":"other","tenant":"north"}','wrong-dataset','test','{}')""", "log")
    output = Path("review.html")

    def inspect(dataset="refunds", tenant="north", fail=False):
        settings = dict(DATABASE_URL=env["DATABASE_URL"].replace("onto@", "inspector@"))
        p = subprocess.run([BIN, "inspect", dataset, tenant, "--output", output], env=settings, capture_output=True)
        assert (p.returncode != 0) == fail, p.stderr

    inspect("wrong", fail=True)
    inspect(tenant="missing", fail=True)
    assert not output.exists()
    inspect()
    html = output.read_text()
    assert hashlib.sha256(config.read_bytes()).hexdigest() in html
    assert aid in html and "pending_reconciliation" in html and "Truncated" in html
    assert "fixture-north" in html and "fixture-south" not in html and "(elapsed)" in html
    assert sql("SELECT status FROM onto_approvals WHERE id='fixture-north'", "log") == "pending"
    sql("DELETE FROM onto_approvals WHERE id IN ('fixture-north','fixture-south')", "log")
    explanation = subprocess.check_output([BIN, "explain", "support", "Charge.amount"], env=env, text=True)
    assert "Charge.amount: allowed" in explanation and "Charge.amount · allowed · Charge.*" in html
    assert html.count("&lt;script&gt;") == 100 and "trace outside view" in html
    for secret in ("<script>", "private-subject", "wrong-tenant", "wrong-dataset", "ch_7", "re_6"):
        assert secret not in html
    inspect(fail=True)
    assert output.read_text() == html
    output.unlink()
    output.symlink_to("missing")
    inspect(fail=True)
    assert not Path("missing").exists()
    output.unlink()


def probe(path, expected):
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=5)
    c.request("GET", path)
    response = c.getresponse()
    assert response.status == expected and response.read() == b"" and response.getheader("Cache-Control") == "no-store"


def project_reload(doctor):
    current = Path("current")
    for name in ("first", "second"):
        root = Path(name)
        root.mkdir()
        (root / "ontology.yaml").write_text(yaml.replace("customers.csv", f"{name}.csv"))
        (root / f"{name}.csv").write_text(Path("customers.csv").read_text().replace("Ana", name))

    def select(name):
        Path("next").symlink_to(name)
        Path("next").replace(current)

    def read_name(sid):
        return json.loads(call("alice", sid, "get", object="Customer", key="7"))["name"]

    select("first")
    env["ONTO_DIR"] = "current"
    try:
        start()
        sid = request("alice")
        assert read_name(sid) == "first"
        assert "PASS candidate plan" in doctor(0, 0, "--preflight", ONTO_DIR="second")
        select("second")
        assert read_name(sid) == "first"
        process.send_signal(signal.SIGHUP)
        wait_for("policy activated")
        assert read_name(request("alice")) == "second"
        select("missing")
        process.send_signal(signal.SIGHUP)
        wait_for("service blocked")
        probe("/readyz", 503)
        select("first")
        process.send_signal(signal.SIGHUP)
        wait_for("policy activated")
        assert read_name(request("alice")) == "first"
    finally:
        del env["ONTO_DIR"]
        stop()


def reload_policy(content, success=True):
    config.write_text(content)
    process.send_signal(signal.SIGHUP)
    wait_for("policy activated" if success else "service blocked")
    probe("/livez", 200)
    probe("/readyz", 200 if success else 503)


def wait_for(marker):
    end = time.monotonic() + 12
    while time.monotonic() < end:
        line = logs.readline()
        if marker in line:
            return json.loads(line)["message"] if line.startswith("{") else line
        if not line:
            if process.poll() is not None:
                break
            time.sleep(0.02)
    raise AssertionError(marker)


def start():
    global process, listen, logs
    with open("service.log", "w") as out:
        process = subprocess.Popen([BIN, "serve"], env=env, stderr=out)
    logs = open("service.log")
    listen = int(wait_for("listening on").strip().split(":")[-1])


def stop():
    process.terminate()
    process.wait(timeout=10)
    logs.close()


def metrics():
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=5)
    c.request("GET", "/metrics")
    r = c.getresponse()
    assert r.status == 200 and r.getheader("Cache-Control") == "no-store"
    assert r.getheader("Content-Type").startswith("text/plain")
    return r.read().decode()


def telemetry():
    assert metrics() == metrics()
    assert "onto_ready 1" in metrics()
    request("sentinel-token", status=403)
    sid = request("alice")
    for i in range(10):
        call("alice", sid, f"sentinel-tool-{i}", 403)
    result, rid = request("alice", sid, "tools/call", dict(name="query", arguments=dict(sql="SELECT 'sentinel-data'")), full=True)
    assert "sentinel-data" in result["content"][0]["text"]
    assert sql(f"SELECT count(*) FROM onto_audit WHERE context->>'request_id'='{rid}'", "log") == "1"
    call("alice", sid, "query", "denied", sql="EXPLAIN SELECT 'sentinel-sql'")
    reload_policy("invalid", False)
    assert "onto_ready 0" in metrics()
    request("alice", status=503)
    reload_policy(yaml)
    text = metrics()
    raw = Path("service.log").read_text()
    assert all(secret not in text + raw for secret in ("sentinel", "alice", "sales-prod", sid, "secret"))
    events = [json.loads(line) for line in raw.splitlines()]
    requests = [e for e in events if e["event"] == "request"]
    assert len(requests) == 16 and len({e["request_id"] for e in requests}) == 16
    event, = [e for e in requests if e["request_id"] == rid]
    assert event["operation"] == "query" and event["outcome"] == "success" and event["delivery"] == "sent"
    assert 'onto_requests_total{operation="query",outcome="error"} 1' in text
    assert 'onto_requests_total{operation="unknown",outcome="denied"} 10' in text
    assert 'onto_request_duration_seconds_bucket{operation="query",le="+Inf"} 2' in text
    assert 'onto_reload_total{outcome="failure"} 1' in text and 'onto_reload_total{outcome="success"} 1' in text
    assert "onto_requests_in_flight 0" in text


def source_acl():
    def scan(code, expected):
        p = subprocess.run([BIN, "doctor", "--data"], env=env, text=True, capture_output=True, timeout=15)
        assert p.returncode == code and expected in p.stdout, p
        assert all(v not in p.stdout + p.stderr for v in ("alice", "private-reader", "secret17")), p

    sql("ALTER TABLE orders ADD COLUMN readers text")
    policy = approval_policy().replace("dataset: review", "dataset: acl").replace(
        "source: postgres://crm/public/orders", "source: postgres://crm/public/orders\n    source_acl: readers"
    )
    for key in ("id", "tenant_id", "owner_id", "missing", "null"):
        reload_policy(policy.replace("source_acl: readers", "source_acl: " + key), False)
    reload_policy(policy)
    scan(0, "PASS Order source_acl")
    explanation = subprocess.check_output([BIN, "explain", "sales", "Nested.total"], env=env, text=True)
    assert "Order row controls: tenant, source ACL" in explanation and "readers" not in explanation
    sql("""UPDATE orders SET readers=CASE WHEN id=99 THEN 'private-reader' ELSE '["alice",1]' END""")
    scan(1, "FAIL Order source_acl invalid_rows=3")
    probe("/readyz", 200)
    alice = request("alice")
    for value in ("NULL", "'[]'", """'["alice",1]'""", """'["Alice","malice"]'"""):
        sql("UPDATE orders SET readers=" + value)
        call("alice", alice, "get", "denied", object="Order", key="42")
    sql("""UPDATE orders SET readers='["alice","eve","priya"]'""")
    assert json.loads(call("alice", alice, "get", object="Nested", key="7"))["total"] == 100
    assert read("eve", request("eve"))[0]["amount"] == 100
    call("alice", alice, "query", "denied", sql='SELECT readers FROM "order"')
    version = read("alice", alice)[1]
    aid = send("alice", alice, intent(version, 70000))[0]["approval_id"]
    review("sam", "approve", aid, 404)
    sql("""UPDATE orders SET readers='["alice","priya"]'""")
    assert review("priya", "approve", aid)["status"] == "stale"
    sql("""UPDATE orders SET readers='["eve"]'""")
    call("alice", alice, "get", "denied", object="Nested", key="7")
    send("alice", alice, intent(version), "act_CorrectAmount", "denied")
    reload_policy(policy.replace("  sales:", "  sales:\n    filters: {Order: {owner_id: subject}}"))
    call("eve", request("eve"), "get", "denied", object="Order", key="42")
    sql("ALTER TABLE orders DROP COLUMN readers")

    Path("scoped.json").write_text("".join(
        json.dumps(dict(tenant_id="north", id=i, name=name, email="x", readers=acl)) + "\n"
        for i, (name, acl) in enumerate([("Ana", '["alice","eve"]'), ("Other", '["eve"]'),
                                        ("Invalid", "alice"), ("Mixed", '["alice",42]')])
    ))
    reload_policy(yaml.replace("customers.csv", "scoped.json\n    source_acl: readers"))
    scan(1, "FAIL Customer source_acl invalid_rows=2")
    rows = call("alice", request("alice"), "query", sql="SELECT name FROM customer")
    assert "Ana" in rows and all(name not in rows for name in ("Other", "Invalid", "Mixed")), rows
    Path("scoped.json").unlink()
    scan(1, "FAIL Customer source_acl scan unavailable")
    reload_policy(yaml)


def workspaces():
    grants = """    - { subject: casey, client_id: sales-bot, tenant: north, purpose: sales, workspace: alpha }
    - { subject: casey, client_id: sales-bot, tenant: south, purpose: sales, workspace: beta }
"""
    policy = yaml.replace("  assignments:\n", "  assignments:\n" + grants)
    reload_policy(policy.replace("workspace: beta", "workspace: alpha"), False)
    reload_policy(policy)
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=5)
    c.request("GET", "/workspaces", headers={"Authorization":"Bearer casey"})
    assert json.loads(c.getresponse().read()) == dict(resource=RESOURCE, workspaces=[
        dict(name="alpha", purpose="sales"), dict(name="beta", purpose="sales")])
    request("casey", status=403)
    request("alice", workspace="alpha", status=403)
    for workspace, amount in [("alpha", 100), ("beta", 900)]:
        sid = request("casey", workspace=workspace)
        row = request("casey", sid, "tools/call", dict(name="get", arguments=dict(object="Order", key="42")), workspace=workspace)
        assert json.loads(row)["amount"] == amount
    request("casey", sid, "tools/list", workspace="alpha", status=403)
    reload_policy(yaml)
    request("casey", sid, "tools/list", workspace="beta", status=403)


def exercise():
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=5)
    c.request("GET", "/.well-known/oauth-protected-resource/mcp")
    metadata = json.loads(c.getresponse().read())
    assert metadata["resource"] == RESOURCE and metadata["authorization_servers"] == [issuer]

    def source_calls():
        return Path("pg.log").read_text().count("user=reader database=crm")

    initial = source_calls()
    assert initial > 0
    for token, code in [
        (None, 401),
        ("expired", 401),
        ("wrong", 401),
        ("limited", 403),
        ("unknown", 403),
        ("offline", 503),
    ]:
        request(token, status=code)
    alice, bob = request("alice"), request("bob")
    request("alice", bob, "tools/list", status=403)
    tools = request("alice", alice, "tools/list")
    assert "amount > 0" not in str(tools) and "act_CorrectAmount" in str(tools)
    action = next(t for t in tools if t["name"] == "act_CorrectAmount")
    assert set(action["inputSchema"]["required"]) == {
        "reason",
        "key",
        "amount",
        "expected_version",
        "idempotency_key",
    }
    assert all(t["name"] not in ("audit", "history") for t in tools)
    call("alice", alice, "query", 403, tenant="south", sql="SELECT 1")
    call("alice", alice, "get", 400, object="Order")
    call("alice", alice, "get", 400, object="Order", key=42)
    invalid.add("alice")
    request("alice", alice, "tools/list", status=401)
    invalid.clear()
    assert source_calls() == initial
    if any(t["name"] == "start_run" for t in tools):  # upgrade fixture starts the older server
        run_id = json.loads(call("alice", alice, "start_run", objective="order review"))["run_id"]
        call("bob", bob, "query", 403, sql="SELECT 1", run_id=run_id)
        call("alice", alice, "query", sql="SELECT 123 AS private_literal", run_id=run_id)
        journal = json.loads(call("alice", alice, "get_run", run_id=run_id))
        assert journal["events"][1]["details"]["rows"] == 1 and "private_literal" not in str(journal)
        assert "request_id" in journal["events"][1]["details"]
    call("alice", alice, "query", "denied", sql="EXPLAIN SELECT * FROM customer")

    def order(user, session, key="42", status=200):
        return call(user, session, "get", status, object="Order", key=key, justification="contact")

    def edit(user, sid, key="42", status=200):
        return call(user, sid, "act_CorrectAmount", status, **intent(version, key=key))

    def total(user, sid):
        return json.loads(call(user, sid, "get", object="Nested", key="7"))["total"]

    with ThreadPoolExecutor() as pool:
        a = pool.submit(total, "alice", alice)
        assert total("bob", bob) == 950 and a.result() == 100
    version = read("alice", alice)[1]
    order("alice", alice, "99", "denied")
    edit("alice", alice, "99", "denied")
    assert sql("SELECT count(*) FROM onto_edits WHERE dataset='sales-prod'", "log") == "0"
    reload_policy(yaml.replace("customers.csv", "postgres://crm/public/customers"))
    assert json.loads(order("alice", request("alice")))["customer"] == {"id": 7, "name": "Ana"}
    for kind in ("csv", "json", "parquet"):
        reload_policy(yaml.replace("customers.csv", "customers." + kind))
        alice, bob = request("alice"), request("bob")
        assert json.loads(order("alice", alice))["customer"] == {"id": "7" if kind == "csv" else 7, "name": "Ana"}
        assert json.loads(order("bob", bob))["customer"] == {"id": "7" if kind == "csv" else 7, "name": "Bob"}
        q = 'SELECT name, (SELECT sum(amount) FROM "order") AS amount FROM customer LEFT JOIN "order" ON CAST(customer.id AS INT)=customer_id'
        result = call("alice", alice, "query", sql=q)
        assert "Ana" in result and "100" in result and "Bob" not in result and "Null" not in result
    reload_policy(yaml)
    alice = request("alice")
    sql("UPDATE orders SET customer_id=8 WHERE tenant_id='north'")
    assert "customer" not in json.loads(order("alice", alice))
    sql("UPDATE orders SET customer_id=7 WHERE tenant_id='north'")
    original = intent(version)
    receipt, _ = send("alice", alice, original)
    assert receipt["status"] == "recorded"
    assert sql("SELECT amount FROM orders WHERE tenant_id='north'") == "100"
    stop()
    start()
    alice, bob = request("alice"), request("bob")
    assert total("alice", alice) == 125 and total("bob", bob) == 950

    def history(tenant):
        return json.loads(subprocess.check_output([BIN, "history", "sales-prod", tenant, "Order", "42"], env=env))

    (item,) = history("north")
    assert not history("south") and item["context"]["subject"] == "alice"
    assert item["before"] == {"amount": "100"} and item["after"] == {"amount": 125} and "id" not in item
    reload_policy(yaml.replace("sales-prod", "other"))
    assert total("alice", request("alice")) == 100
    filtered = yaml.replace("    reads:", "    filters: {Order: {owner_id: subject}}\n    reads:")
    reload_policy(filtered.replace("set: [amount]", "set: [owner_id]"), False)
    reload_policy(filtered.replace("owner_id: subject", "owner_id: unknown"), False)
    reload_policy(filtered)
    eve = request("eve")
    order("eve", eve, status="denied")
    edit("eve", eve, status="denied")
    alice = request("alice")
    assert total("alice", alice) == 125
    version = read("alice", alice)[1]
    with ThreadPoolExecutor() as pool:
        pending = pool.submit(order, "paused", alice)
        pending_edit = pool.submit(edit, "paused", alice)
        pause.wait(5)
        config.write_text("\n".join(line for line in yaml.splitlines() if "subject: alice" not in line))
        process.send_signal(signal.SIGHUP)
        resume.set()
        assert "125" in pending.result()
        assert "recorded" in pending_edit.result()
        wait_for("policy activated")
    send("alice", alice, original, status=403)
    request("alice", status=403)
    assert len(history("north")) == 2
    request("bob", bob, "tools/list", status=403)
    assert total("bob", request("bob")) == 950
    reload_policy(yaml.replace("    tenant_key: tenant_id", "", 1), False)
    reload_policy(yaml.replace("tenant_key: tenant_id", "tenant_key: id"), False)
    reload_policy(yaml.replace("tenant_id", "missing"), False)
    request("bob", status=503)
    reload_policy(yaml.replace("subject: eve", "subject: bob"), False)
    reload_policy(yaml.replace("SELECT * FROM totals", "SELECT * FROM absent"), False)
    reload_policy(yaml.replace("amount > 0", "private_field > 0"), False)
    reload_policy(yaml.replace("Customer.name", "Customer.name, Customer.email"))
    alice = request("alice")
    version = read("alice", alice)[1]
    assert "a@example.org" in order("alice", alice)
    assert sql("SELECT count(*) FROM onto_audit WHERE 'Customer.email'=ANY(identifiers)", "log") == "1"
    assert "secret" not in sql("SELECT string_agg(context::text, ',') FROM onto_audit", "log")
    sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
    request("alice", status=503)
    order("alice", alice, status=503)
    pending = intent(version)
    send("alice", alice, pending, status=503)
    send("alice", alice, original, status=503)
    assert sql("SELECT count(*) FROM onto_edits WHERE dataset='sales-prod'", "log") == "2"
    sql("ALTER TABLE unavailable RENAME TO onto_audit", "log")
    assert read("alice", alice)[1] == version
    assert send("alice", alice, pending)[0]["status"] == "recorded"
    assert send("alice", alice, original)[0] == receipt


@contextmanager
def hold(db, statement):
    with subprocess.Popen(
        ["psql", "-XqAt", "-h", os.getcwd(), "-U", "onto", "-p", str(port), "-d", db, "-v", "ON_ERROR_STOP=1"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as proc:
        proc.stdin.write(f"BEGIN; {statement}; SELECT 'locked';\n")
        proc.stdin.flush()
        assert proc.stdout.readline().strip() == "locked"
        try:
            yield
        finally:
            proc.stdin.close()


def wait_for_lock(db):
    end = time.monotonic() + 6
    while time.monotonic() < end:
        if (
            sql(
                "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'",
                db,
            )
            != "0"
        ):
            return
    raise AssertionError("request never reached the lock")


def race(left, right):
    gate = threading.Barrier(2)

    def run(fn):
        gate.wait(5)
        return fn()

    with ThreadPoolExecutor() as pool:
        a, b = pool.submit(run, left), pool.submit(run, right)
        return a.result(), b.result()


def budgets():
    original = env.copy()
    config.write_text(yaml.replace("sales-prod", "budgets"))
    env.update(ONTO_MAX_IN_FLIGHT="2", ONTO_QUERY_TIMEOUT_MS="2000", ONTO_QUERY_MEMORY_MIB="16",
               ONTO_MAX_RESULT_ROWS="2", ONTO_MAX_RESULT_BYTES="1024", ONTO_SHUTDOWN_TIMEOUT_MS="1000")
    start()
    try:
        sid = request("alice")

        def query(statement, reason=None):
            result, _ = request("alice", sid, "tools/call", dict(name="query", arguments=dict(sql=statement)), full=True)
            assert result["isError"] == bool(reason), result
            if reason:
                assert result["_meta"]["onto/limit"] == reason and "structuredContent" not in result
            return result

        query("SELECT * FROM (VALUES (1),(2),(3)) ORDER BY 1 LIMIT 2")
        query("SELECT * FROM (VALUES (1),(2),(3))", "result_rows")
        def raw(method, params, rid=1):
            conn = http.client.HTTPConnection("127.0.0.1", listen, timeout=5)
            conn.request("POST", "/mcp", json.dumps(dict(jsonrpc="2.0", method=method, id=rid, params=params)),
                         {"Authorization": "Bearer alice", "Mcp-Session-Id": sid, "Content-Type": "application/json"})
            return conn

        params = dict(name="query", arguments=dict(sql="SELECT 'é' AS txt"))
        size = len(raw("tools/call", params, "").getresponse().read())
        exact = raw("tools/call", params, "x" * (1024 - size)).getresponse().read()
        assert len(exact) == 1024 and not json.loads(exact)["result"]["isError"]
        over = raw("tools/call", params, "x" * (1025 - size)).getresponse().read()
        assert len(over) <= 1024 and json.loads(over)["error"]["data"]["onto/limit"] == "result_bytes"
        discovery = json.loads(raw("tools/list", {}).getresponse().read())
        assert discovery["error"]["data"]["onto/limit"] == "result_bytes"
        query("SELECT repeat('é', 600) AS txt", "result_bytes")
        query("SELECT repeat('x', 18000000) AS txt", "memory")
        with ThreadPoolExecutor() as pool:
            with hold("crm", "LOCK orders IN ACCESS EXCLUSIVE MODE"):
                conn = raw("tools/call", dict(name="query", arguments=dict(sql='SELECT * FROM "order"')))
                wait_for_lock("crm")
                conn.close()
                end = time.monotonic() + 1.5
                while "onto_requests_in_flight 0" not in metrics():
                    assert time.monotonic() < end
                    time.sleep(0.02)
                reads = [pool.submit(query, 'SELECT * FROM "order"', "deadline") for _ in range(2)]
                wait_for_lock("crm")
                end = time.monotonic() + 1
                while "onto_requests_in_flight 2" not in metrics():
                    assert time.monotonic() < end
                request("offline", status=429)
                assert time.monotonic() < end
                probe("/readyz", 200)
                for future in reads:
                    future.result(timeout=4)
            query("SELECT 1")
            assert 'onto_limit_rejections_total{reason="deadline"} 2' in metrics()
            _, version = read("alice", sid)
            args = intent(version)
            with hold("log", "LOCK onto_versions IN ACCESS EXCLUSIVE MODE"):
                pending = pool.submit(send, "alice", sid, args)
                wait_for_lock("log")
                process.terminate()
                wait_for("draining")
                probe("/readyz", 503)
                probe("/livez", 200)
                request("alice", status=503)
                process.send_signal(signal.SIGHUP)
            receipt = pending.result()[0]
            assert receipt["status"] == "recorded" and process.wait(timeout=3) == 0
            stop()
            start()
            request("alice", sid, "ping", status=403)
            sid = request("alice")
            assert send("alice", sid, args)[0] == receipt
            args = intent(read("alice", sid)[1], 128)
            with hold("log", "LOCK onto_versions IN ACCESS EXCLUSIVE MODE"):
                pending = pool.submit(send, "alice", sid, args)
                wait_for_lock("log")
                process.send_signal(signal.SIGINT)
                wait_for("draining")
                process.terminate()
                assert process.wait(timeout=3) != 0
                wait_for("forced shutdown")
                try:
                    pending.result()
                except ConnectionError:
                    pass
                else:
                    raise AssertionError("unexpected write response")
            stop()
            start()
            sid = request("alice")
            recorded = send("alice", sid, args)[0]
            assert recorded["status"] == "recorded"
            process.kill()
            process.wait(timeout=3)
            stop()
            start()
            assert send("alice", request("alice"), args)[0] == recorded
            assert sql("SELECT count(*) FROM onto_edits WHERE dataset='budgets'", "log") == "2"
    finally:
        stop()
        config.write_text(yaml)
        env.clear()
        env.update(original)


def reliable_edits():
    def operator(cmd, tenant, *args):
        return json.loads(subprocess.check_output([BIN, cmd, "race", tenant, *args], env=env))

    # The seeded v0.3.0 overlay survived both startup migrations.
    reload_policy(yaml.replace("sales-prod", "upgrade"))
    old, _ = read("alice", request("alice"))
    assert old["amount"] == 115
    assert sql("SELECT count(*) FROM onto_edits WHERE dataset='upgrade' AND retry IS NULL", "log") == "1"

    policy = yaml.replace("sales-prod", "race").replace("customers.csv", "postgres://crm/public/customers")
    policy += """
  CorrectCustomer:
    on: Order
    set: [customer_id]
    purposes: [sales]
  Override:
    on: Order
    set: [amount]
    purposes: [sales]
"""
    reload_policy(policy.replace("Order.*", "Order.amount"), False)
    reload_policy(policy)
    alice, eve, bob = request("alice"), request("eve"), request("bob")
    (one, v), (two, other) = race(lambda: read("alice", alice), lambda: read("eve", eve))
    assert one == two and one["amount"] == 100 and v == other
    for obj in ("Customer", "Nested"):
        result, _ = request(
            "alice", alice, "tools/call", dict(name="get", arguments=dict(object=obj, key="7")), full=True
        )
        assert not result["isError"] and "_meta" not in result
    args = intent(v)
    assert send("alice", alice, args | dict(amount=-1))[0] == {"status": "unavailable"}
    assert read("alice", alice)[1] == v
    send("alice", alice, args, status="duplicate")
    send("alice", alice, args | {"expected_version": "oops"}, status=400)
    send("alice", alice, dict(key="42", reason="verified", amount=125), status=400)
    a, b = race(lambda: send("alice", alice, args), lambda: send("eve", eve, intent(v, 140)))
    loser = a if a[0]["status"] == "conflict" else b
    (decision,) = operator("audit", "north", loser[1])
    assert decision["outcome"] == "conflict" and decision["context"]["decision"] == "denied"
    assert sorted([a[0]["status"], b[0]["status"]]) == ["conflict", "recorded"]
    winner = 125 if a[0]["status"] == "recorded" else 140
    row, updated = read("alice", alice)
    assert row["amount"] == winner and updated != v
    assert str(winner) == sql(
        "SELECT after->>'amount' FROM onto_edits WHERE dataset='race' AND before->>'amount'='100'", "log"
    )
    assert json.loads(call("alice", alice, "get", object="Nested", key="7"))["total"] == winner

    # Hold the customer scan after the reader took its snapshot. Orders can still change.
    retry = intent(updated, 100)
    with ThreadPoolExecutor() as pool:
        with hold("crm", "LOCK customers IN ACCESS EXCLUSIVE MODE"):
            paused = pool.submit(read, "alice", alice)
            wait_for_lock("crm")
            send("alice", alice, retry, status="drop")
        assert paused.result() == (row, updated)
    stop()
    # Restore the populated v0.4 schema, then run the upgrade twice before replay.
    sql("DROP TABLE onto_policy, onto_approvals; ALTER TABLE onto_edits DROP COLUMN writer_version", "log")
    start()
    reload_policy(policy)
    alice, eve, bob = request("alice"), request("eve"), request("bob")
    row, latest = read("alice", alice)
    assert row["amount"] == 100 and latest not in (v, updated)
    assert send("alice", alice, intent(v))[0] == {"status": "conflict"}
    replay, request_id = send("alice", alice, dict(reversed(list(retry.items()))))
    assert replay["status"] == "recorded"
    receipt = replay["receipt"]
    entries = operator("audit", "north", receipt)
    assert [e["outcome"] for e in entries] == ["recorded", "replayed"]
    assert entries[1]["context"]["request_id"] == request_id
    assert all(e["context"]["decision"] == "allowed" for e in entries)
    assert entries[0]["context"]["request_id"] != request_id
    assert operator("audit", "north", request_id) == entries[1:]
    assert not operator("audit", "south", receipt)
    assert "verified" not in str(entries) and retry["idempotency_key"] not in str(entries)

    sql("INSERT INTO orders VALUES ('north',43,7,20,'alice')")
    for change in (
        dict(amount=101),
        dict(amount="100"),
        dict(reason="changed"),
        dict(expected_version=latest),
        dict(key="43"),
    ):
        assert send("alice", alice, retry | change)[0] == {"status": "idempotency_mismatch"}
    assert send("alice", alice, retry, "act_Override")[0] == {"status": "idempotency_mismatch"}
    same = intent(latest, 175)
    first, second = race(lambda: send("alice", alice, same), lambda: send("alice", alice, same))
    assert first[0] == second[0] and first[0]["status"] == "recorded"
    assert [e["outcome"] for e in operator("audit", "north", first[0]["receipt"])] == ["recorded", "replayed"]
    assert send("alice", alice, retry)[0] == replay
    assert len(operator("history", "north", "Order", "42")) == 3
    _, current = read("alice", alice)
    link = dict(key="42", reason="verified", customer_id=8, expected_version=current, idempotency_key=str(uuid4()))
    a, b = race(
        lambda: send("alice", alice, link, "act_CorrectCustomer"), lambda: send("eve", eve, intent(current, 155))
    )
    assert sorted([a[0]["status"], b[0]["status"]]) == ["conflict", "recorded"]

    _, north = read("alice", alice)
    _, south = read("bob", bob)
    _, next_order = read("alice", alice, "43")
    with ThreadPoolExecutor() as pool:
        with hold(
            "log", "SELECT FROM onto_versions WHERE dataset='race' AND tenant='north' AND key='42' FOR UPDATE"
        ):
            waiting = pool.submit(send, "alice", alice, intent(north, 190))
            wait_for_lock("log")
            independent = retry | dict(expected_version=south)
            assert send("bob", bob, independent)[0]["status"] == "recorded"
            assert send("alice", alice, intent(next_order, 30, "43"))[0]["status"] == "recorded"
            assert not waiting.done()
        assert waiting.result()[0]["status"] == "recorded"
    # One retry key racing on different records must still have a single winner.
    change = intent(read("alice", alice)[1], 200)
    alternate = change | dict(key="43", expected_version=read("alice", alice, "43")[1])
    a, b = race(lambda: send("alice", alice, change), lambda: send("alice", alice, alternate))
    assert sorted([a[0]["status"], b[0]["status"]]) == ["idempotency_mismatch", "recorded"]
    if any(t["name"] == "apply_batch" for t in request("alice", alice, "tools/list")):
        before = [read("alice", alice, key) for key in ("42", "43")]
        steps = [dict(action="CorrectAmount", key=key, expected_version=version, params={"amount": n})
                 for key, (_, version), n in zip(("42", "43"), before, (301, 302))]
        draft = dict(reason="checked together", steps=steps)
        assert send("alice", alice, draft, "check_batch")[0]["status"] == "preview"
        batch = draft | dict(idempotency_key=str(uuid4()))
        for update, expected in [(dict(expected_version=str(uuid4())), "conflict"),
                                 (dict(params={"amount": -1}), "unavailable")]:
            bad = batch | dict(steps=[steps[0], steps[1] | update])
            assert send("alice", alice, bad, "apply_batch")[0]["status"] == expected
            assert before == [read("alice", alice, key) for key in ("42", "43")]
        assert send("bob", bob, batch, "apply_batch")[0]["status"] != "recorded"
        a, b = race(lambda: send("alice", alice, batch, "apply_batch"),
                    lambda: send("alice", alice, batch, "apply_batch"))
        assert a[0] == b[0] and a[0]["status"] == "recorded"
        assert len(set(a[0]["receipts"])) == 2
        for item in a[0]["receipts"]:
            assert [e["outcome"] for e in operator("audit", "north", item)] == ["recorded", "replayed"]
        assert [read("alice", alice, k)[0]["amount"] for k in ("42", "43")] == [301, 302]
        changed = batch | dict(steps=[steps[0], steps[1] | dict(params={"amount": 303})])
        assert send("alice", alice, changed, "apply_batch")[0]["status"] == "idempotency_mismatch"
    reload_policy(policy.replace("amount: {}", "amount: {tags: [identifier]}"))
    history = operator("history", "north", "Order", "42")
    assert history[1]["context"]["receipt"] == receipt
    assert all("reason" not in h and "amount" not in h["after"] and "amount" not in h["before"] for h in history)
    reload_policy(policy.replace("    reads:", "    filters: {Order: {owner_id: subject}}\n    reads:"))
    sql("UPDATE orders SET owner_id='eve' WHERE tenant_id='north' AND id=42")
    assert send("alice", request("alice"), retry)[0] == {"status": "unavailable"}


def review(user, operation, approval_id=None, status=200, **extra):
    body = dict(operation=operation, **extra)
    if approval_id is not None:
        body["approval_id"] = approval_id
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=15)
    c.request(
        "POST",
        "/approvals",
        json.dumps(body),
        {"Content-Type": "application/json", "Authorization": "Bearer " + user},
    )
    r = c.getresponse()
    UUID(r.headers["Onto-Request-Id"])
    if status == "drop":
        assert r.status == 200
        r.close()
        c.close()
        return
    data = r.read()
    assert r.status == status, (operation, r.status, data)
    if status == 200:
        return json.loads(data)
    assert not data


def reviewer_cli(op, aid, confirm):
    import pty
    import select

    # The token arrives on a pipe. Give the CLI a separate controlling terminal.
    setup = """import fcntl, os, sys, termios
os.setsid()
fcntl.ioctl(1, termios.TIOCSCTTY, 0)
os.execv(sys.argv[1], sys.argv[1:])"""
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [sys.executable, "-c", setup, BIN, "approvals", op, aid],
            stdin=subprocess.PIPE,
            stdout=slave,
            stderr=slave,
            env=dict(ONTO_SERVER=issuer, ONTO_SERVER_CA=env["ONTO_OAUTH_CA"], ONTO_DIR="/missing"),
        ) as proc:
            os.close(slave)
            slave = None
            try:
                proc.stdin.write(b"priya\n")
                proc.stdin.close()
                output = b""
                while b"to confirm: " not in output:
                    assert select.select([master], [], [], 10)[0], output
                    chunk = os.read(master, 4096)
                    assert chunk, output
                    output += chunk
                assert b"reason" in output and b"\x1b" not in output and aid.encode() in output
                os.write(master, (f"{op} {aid}\n" if confirm else "no\n").encode())
                # Drain the terminal so the session leader can close it on macOS.
                while select.select([master], [], [], 10)[0]:
                    try:
                        if not os.read(master, 4096):
                            break
                    except OSError:
                        break
                assert (proc.wait(timeout=10) == 0) == confirm
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        if slave is not None:
            os.close(slave)
        os.close(master)


def approval_policy():
    policy = (
        yaml.replace("sales-prod", "review")
        .replace(
            "objects:",
            """    - { subject: priya, client_id: review-cli, tenant: north, purpose: finance }
    - { subject: sam, client_id: review-cli, tenant: north, purpose: finance }
    - { subject: alice, client_id: review-cli, tenant: north, purpose: finance }
    - { subject: lee, client_id: review-cli, tenant: south, purpose: finance }
objects:""",
        )
        .replace(
            "purposes:",
            """purposes:
  finance:
    reads: [Order.id, Order.amount]
  restricted:
    reads: [Order.id]
    filters: {Order: {owner_id: subject}}""",
            1,
        )
    )
    policy += """    approval:
      when: "amount > 50000"
      purpose: finance
      expires_in_seconds: 86400
"""
    return policy


def approvals():
    policy = approval_policy()
    for bad in ("amount", "absent > 0", "NULL", "random() > 0.5", "now() IS NOT NULL", "(SELECT true)"):
        reload_policy(policy.replace("amount > 50000", bad), False)
    for bad in ("-1", "0", "1.5"):
        reload_policy(policy.replace("86400", bad), False)
    reload_policy(policy.replace("purpose: finance\n", "purpose: absent\n"), False)
    reload_policy(policy.replace("amount: {}", "amount: {tags: [identifier]}"), False)
    reload_policy(policy.replace("Order.id, Order.amount", "Order.id"), False)
    reload_policy(policy + "  Bypass: {on: Order, set: [amount], purposes: [sales]}\n", False)
    reload_policy(policy.replace("amount > 50000", "NULLIF(amount, 60000) > 50000"))
    alice = request("alice")
    assert send("alice", alice, intent(read("alice", alice)[1], 60000))[0]["status"] == "unavailable"
    sql("UPDATE orders SET amount=10000,owner_id='alice' WHERE tenant_id='north' AND id=42")
    reload_policy(policy)
    alice = request("alice")
    tools = {t["name"]: t for t in request("alice", alice, "tools/list")}
    assert tools["preview_CorrectAmount"]["annotations"]["readOnlyHint"]
    assert "approval_status" in tools and "50000" not in str(tools) and "approve" not in tools
    assert "apply_batch" not in tools and "check_batch" not in tools
    initial, v = read("alice", alice)
    for amount in [0, 50000, 50001]:
        args = intent(v, amount)
        del args["idempotency_key"]
        data = send("alice", alice, args, "preview_CorrectAmount")[0]
        if amount == 0:
            assert data == {"status": "unavailable"}
        else:
            assert data["before"] == {"amount": 10000} and data["after"] == {"amount": amount}
            assert data["requires_approval"] == (amount > 50000)
            assert data.get("expires_in_seconds") == (86400 if amount > 50000 else None)
    assert sql("SELECT count(*) FROM onto_approvals", "log") == "0"
    args = intent(v, 60000) | dict(reason="invoice\x1b[31m")
    sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
    send("alice", alice, args, status=503)
    sql("ALTER TABLE unavailable RENAME TO onto_audit", "log")
    assert sql("SELECT count(*) FROM onto_approvals", "log") == "0"
    a, b = race(lambda: send("alice", alice, args), lambda: send("alice", alice, args))
    pending = a[0]
    assert pending == b[0] and pending["status"] == "pending"
    aid = pending["approval_id"]
    assert read("alice", alice) == (initial, v)
    assert send("alice", alice, args | dict(amount=100))[0]["status"] == "idempotency_mismatch"
    stop()
    # Restore v0.5's populated approval table, then migrate twice without losing a pending decision.
    sql(
        """DROP INDEX onto_outstanding_charge;
        ALTER TABLE onto_approvals DROP CONSTRAINT onto_execution_status,
        DROP COLUMN provider_key, DROP COLUMN provider_ref, DROP COLUMN requires_review,
        ADD CHECK(status IN ('pending','recorded','rejected','expired','stale'))""",
        "log",
    )
    start()
    reload_policy(policy)
    alice = request("alice")

    def status(i):
        return send("alice", alice, dict(approval_id=i), "approval_status")[0]

    assert send("alice", alice, args)[0] == pending == status(aid)
    assert send("eve", request("eve"), dict(approval_id=aid), "approval_status")[0] == {"status": "unavailable"}
    for user in ("alice-review", "lee"):
        assert review(user, "list") == []
        for op in ("show", "approve", "reject"):
            review(user, op, aid, 404)
    review("alice", "list", status=403)
    review("priya-use", "list", status=403)
    review("expired", "list", status=401)
    review("priya", "approve", aid, 400, amount=42)
    review("priya", "approve", str(uuid4()), 404)
    assert review("priya", "list") == [
        dict(approval_id=aid, action="CorrectAmount", object="Order", key="42", expires_at=pending["expires_at"])
    ]
    info = review("priya", "show", aid)
    assert (
        info["requester"]["subject"] == "alice"
        and info["reason"] == args["reason"]
        and info["before"] == {"amount": 10000}
    )
    assert "owner_id" not in str(info) and "customer_id" not in str(info)
    cli_env = dict(ONTO_SERVER=issuer, ONTO_SERVER_CA=env["ONTO_OAUTH_CA"], ONTO_DIR="/missing")
    assert json.loads(
        subprocess.check_output([BIN, "approvals", "list"], env=cli_env, input=b"priya\n")
    ) == review("priya", "list")
    assert (
        json.loads(subprocess.check_output([BIN, "approvals", "show", aid], env=cli_env, input=b"priya\n")) == info
    )
    assert (
        subprocess.run(
            [BIN, "approvals", "approve", aid],
            env=cli_env,
            input=b"priya\n",
            start_new_session=True,
            capture_output=True,
        ).returncode
        != 0
    )
    reviewer_cli("approve", aid, False)
    assert status(aid) == pending
    sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
    review("priya", "approve", aid, 503)
    sql("ALTER TABLE unavailable RENAME TO onto_audit", "log")
    assert status(aid) == pending and read("alice", alice) == (initial, v)
    review("priya", "approve", aid, "drop")
    result = review("priya", "approve", aid)
    assert result["status"] == "recorded" and status(aid) == result | dict(expires_at=pending["expires_at"])
    if "start_run" in tools:
        rid = json.loads(call("alice", alice, "start_run", objective="check approval"))["run_id"]
        send("alice", alice, dict(approval_id=aid, run_id=rid), "approval_status")
        journal = json.loads(call("alice", alice, "get_run", run_id=rid))
        evidence = journal["events"][-1]["details"]
        assert evidence["receipt"] == result["receipt"] and evidence["approval_id"] == aid
    assert send("alice", alice, args)[0] == pending
    for user, op in [("sam", "approve"), ("priya", "reject")]:
        assert review(user, op, aid) == dict(approval_id=aid, status="already_decided")
    row, updated = read("alice", alice)
    assert row["amount"] == 60000 and updated != v
    assert sql("SELECT amount FROM orders WHERE tenant_id='north' AND id=42") == "10000"
    audit = json.loads(subprocess.check_output([BIN, "audit", "review", "north", aid], env=env))
    assert {e["context"]["subject"] for e in audit} == {"alice", "priya", "sam"}
    assert all(s not in str(audit) for s in ("invoice", args["idempotency_key"], "owner_id", "60000"))
    assert (
        len(json.loads(subprocess.check_output([BIN, "history", "review", "north", "Order", "42"], env=env))) == 1
    )

    def queue():
        return send("alice", alice, intent(read("alice", alice)[1], 70000))[0]["approval_id"]

    i = queue()
    sql("UPDATE orders SET owner_id='eve' WHERE tenant_id='north' AND id=42")
    assert review("priya", "approve", i)["status"] == "stale"
    sql("UPDATE orders SET owner_id='alice' WHERE tenant_id='north' AND id=42")
    assert status(i)["status"] == "stale"
    i = queue()
    sql("UPDATE orders SET id=142 WHERE tenant_id='north' AND id=42")
    review("priya", "approve", i, 404)
    assert status(i) == {"status": "unavailable"}
    sql("UPDATE orders SET id=42 WHERE tenant_id='north' AND id=142")
    assert status(i)["status"] == "stale"
    i = queue()
    sql(f"UPDATE onto_approvals SET expires_at=clock_timestamp()+interval '1 second' WHERE id='{i}'", "log")
    with ThreadPoolExecutor() as pool:
        with hold("log", "SELECT FROM onto_versions WHERE dataset='review' FOR UPDATE"):
            waiting = pool.submit(review, "priya", "approve", i)
            wait_for_lock("log")
            sql("SELECT pg_sleep(1.05)", "log")
        assert waiting.result()["status"] == "expired"
    assert review("priya", "list") == []
    i = queue()
    reload_policy(policy.replace("subject: alice, client_id: sales-bot", "subject: ann, client_id: sales-bot"))
    review("priya", "show", i, 404)
    reload_policy(policy)
    alice = request("alice")
    assert status(i)["status"] == "stale"
    # Routing changes cannot turn a retry into an immediate edit.
    old = intent(read("alice", alice)[1], 60000)
    queued = send("alice", alice, old)[0]
    reload_policy(policy.replace("amount > 50000", "false"))
    alice = request("alice")
    assert send("alice", alice, old)[0] == queued
    assert status(queued["approval_id"])["status"] == "stale"
    reload_policy(policy)
    alice = request("alice")
    for decision in ("approve", "reject"):
        i = queue()
        a, b = race(lambda: review("priya", "approve", i), lambda: review("sam", decision, i))
        assert "already_decided" in (a["status"], b["status"])
        assert status(i)["status"] in ("recorded", "rejected")
    i, j = queue(), queue()
    a, b = race(lambda: review("priya", "approve", i), lambda: review("sam", "approve", j))
    assert sorted([a["status"], b["status"]]) == ["recorded", "stale"]
    i = queue()
    direct = intent(read("alice", alice)[1], 50000)
    a, b = race(lambda: review("priya", "approve", i), lambda: send("alice", alice, direct)[0])
    assert (a["status"], b["status"]) in [("recorded", "conflict"), ("stale", "recorded")]

    filtered = policy.replace("  finance:", "  finance:\n    filters: {Order: {owner_id: subject}}")
    reload_policy(filtered)
    alice = request("alice")
    sql("UPDATE orders SET owner_id='priya' WHERE tenant_id='north' AND id=42")
    i = queue()
    assert review("sam", "list") == []
    review("sam", "approve", i, 404)
    assert review("priya", "reject", i)["status"] == "rejected"

    # Seven distinct intents, including a lost approval reply.
    reload_policy(policy.replace("dataset: review", "dataset: demo"))
    sql("INSERT INTO orders SELECT 'north',n,7,10000,'alice' FROM generate_series(51,57) n")
    alice = request("alice")

    def total():
        return json.loads(call("alice", alice, "get", object="Totals", key="7"))["total"]

    base = total()
    for n in range(51, 58):
        key = str(n)
        args = intent(read("alice", alice, key)[1], 50000 if n <= 55 else 60000, key)
        if n == 56:
            send("alice", alice, args, status="drop")
        data = send("alice", alice, args)[0]
        if n <= 55:
            assert data["status"] == "recorded"
            continue
        assert total() == base + 200000
        aid = data["approval_id"]
        if n == 56:
            reviewer_cli("reject", aid, False)
            assert status(aid) == data
            reviewer_cli("reject", aid, True)
            assert send("alice", alice, args)[0] == data
            assert status(aid)["status"] == "rejected"
        else:
            review("priya", "approve", aid, "drop")
            reviewer_cli("approve", aid, True)
            assert status(aid)["status"] == "recorded"
    assert total() == base + 250000
    assert sql("SELECT count(*) FROM onto_edits WHERE dataset='demo'", "log") == "6"
    assert sql("SELECT count(*) FROM onto_approvals WHERE dataset='demo' AND status='rejected'", "log") == "1"
    assert (
        sql(
            "SELECT count(*) FROM onto_audit WHERE context->>'dataset'='demo' AND operation='CorrectAmount' AND (outcome='pending' OR (outcome='recorded' AND NOT context ? 'approval_id'))",
            "log",
        )
        == "7"
    )
    print("approvals passed")


class Stripe(BaseHTTPRequestHandler):
    charges = {}
    refunds = {}
    attempts = []
    modes = {}
    gets = []

    def log_message(self, *args):
        pass

    def reply(self, data, status=200):
        raw = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def auth(self):
        assert self.headers["Authorization"] == "Bearer sk_test_ontoFixture"
        assert "Mcp-Session-Id" not in self.headers

    def do_GET(self):
        self.auth()
        self.gets.append(self.path)
        assert "Idempotency-Key" not in self.headers
        if self.path.startswith("/v1/charges/"):
            self.reply(self.charges[self.path.split("/")[-1]])
        elif self.path.startswith("/v1/refunds?"):
            q = parse_qs(self.path.split("?")[1])
            assert set(q) == {"charge", "limit"}
            charge = q["charge"][0]
            if self.modes.get(charge) == "offline":
                return self.reply({}, 503)
            self.reply(
                dict(
                    object="list",
                    has_more=self.modes.get(charge) == "partial",
                    data=[v for v in self.refunds.values() if v["charge"] == charge],
                )
            )
        else:
            assert self.path.startswith("/v1/refunds/re_")
            self.reply(next(v for v in self.refunds.values() if v["id"] == self.path.split("/")[-1]))

    def do_POST(self):
        self.auth()
        key = self.headers["Idempotency-Key"]
        if self.path.endswith("/cancel"):
            assert self.path == f"/v1/refunds/{self.refunds[key.removeprefix('cancel-')]['id']}/cancel"
            assert key.startswith("cancel-")
            item = self.refunds[key[7:]]
            assert item["status"] == "requires_action"
            item["status"] = "canceled"
            return self.reply(item)
        assert self.path == "/v1/refunds"
        UUID(key)
        form = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        assert set(form) == {"charge", "amount", "metadata[onto_id]"}
        charge = form["charge"][0]
        aid = form["metadata[onto_id]"][0]
        amount = int(form["amount"][0])
        UUID(aid)
        self.attempts.append((key, charge, aid, amount))
        mode = self.modes.pop(charge, "succeeded")
        if mode == "before":
            return self.reply({"error": "sensitive error"}, 503)
        if key not in self.refunds:
            state = mode if mode in ("failed", "requires_action", "pending") else "succeeded"
            self.refunds[key] = dict(
                object="refund",
                id=f"re_{len(self.refunds) + 1}",
                amount=amount,
                currency="usd",
                charge=charge,
                status=state,
                metadata=dict(onto_id=aid),
            )
            if state == "succeeded":
                self.charges[charge]["amount_refunded"] += amount
        item = self.refunds[key]
        assert (item["charge"], item["amount"], item["metadata"]["onto_id"]) == (charge, amount, aid)
        if mode == "lost":
            self.close_connection = True
            return
        if mode == "mismatch":
            return self.reply(item | dict(amount=1))
        if mode == "audit":
            sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
        self.reply(item)


def restore_shared():
    # Only this fixture's private cluster. Keep the originals intact for rollback.
    for db, variable in [("log", "DATABASE_URL"), ("crm", "CRM_DATABASE_URL")]:
        connection = ["-h", os.getcwd(), "-U", "onto", "-p", str(port)]
        restored = "restored_" + db
        sql("CREATE DATABASE " + restored, "postgres")
        subprocess.run(["pg_dump", *connection, "-Fc", "-f", db + ".dump", db], check=True)
        subprocess.run(["pg_restore", *connection, "-e", "-d", restored, db + ".dump"], check=True)
        env[variable] = env[variable].replace("/" + db + "?", "/" + restored + "?")


def sandbox(upgrade=None):
    global BIN
    policy = (
        (SPECS / "execution.md")
        .read_text()
        .split("```yaml\n")[1]
        .split("```")[0]
        .replace("https://identity.example.com", issuer)
    )
    policy = policy.replace(
        "objects:",
        """    - { subject: bob, client_id: sales-bot, tenant: south, purpose: support }
    - { subject: sam, client_id: review-cli, tenant: north, purpose: finance }
    - { subject: lee, client_id: review-cli, tenant: south, purpose: finance }
objects:""",
    )
    sql("""CREATE TABLE charges(tenant_id text, id text, amount bigint, currency text, refunded bigint, PRIMARY KEY(tenant_id,id));
           INSERT INTO charges SELECT 'north','ch_'||n,100000,'usd',0 FROM generate_series(1,30) n;
           INSERT INTO charges VALUES ('south','ch_31',100000,'usd',0);
           GRANT SELECT ON charges TO reader""")
    for n in range(1, 32):
        key = f"ch_{n}"
        Stripe.charges[key] = dict(
            object="charge",
            id=key,
            livemode=False,
            amount_captured=100000,
            amount_refunded=0,
            currency="usd",
            paid=True,
            captured=True,
            status="succeeded",
            metadata=dict(onto_dataset="refunds", onto_tenant="north" if n <= 30 else "south"),
        )
    reload_policy(policy, False)
    stop()
    config.write_text(policy)
    rejected(env | dict(ONTO_STRIPE_TEST_KEY="sk_live_invalid"))
    stripe = ThreadingHTTPServer(("127.0.0.1", 0), Stripe)
    stripe.socket = tls.wrap_socket(stripe.socket, server_side=True)
    threading.Thread(target=stripe.serve_forever, daemon=True).start()
    env.update(
        ONTO_STRIPE_TEST_KEY="sk_test_ontoFixture",
        ONTO_FIXTURE_CA=env["ONTO_OAUTH_CA"],
        ONTO_FIXTURE_PORT=str(stripe.server_port),
    )
    start()
    try:
        for bad in (
            policy.replace("stripe_test_refund", "http"),
            policy.replace("amount, currency", "amount"),
            policy.replace("purpose: finance\n", "purpose: support\n"),
            policy.replace("    approval:", "    invalid:"),
        ):
            reload_policy(bad, False)
        reload_policy(policy)
        alice = request("alice")

        def version(n):
            return request(
                "alice",
                alice,
                "tools/call",
                dict(name="get", arguments=dict(object="Charge", key=f"ch_{n}")),
                full=True,
            )[0]["_meta"]["onto/recordVersion"]

        def plan(n, amount=25000):
            return intent(version(n), amount, f"ch_{n}") | dict(currency="usd")

        def submit(args, code=200):
            out = send("alice", alice, args, "act_Refund", code)
            return out[0] if out else None

        def status(aid):
            return send("alice", alice, dict(approval_id=aid), "approval_status")[0]

        def reconcile(aid):
            return review("priya", "reconcile", aid)

        tools = {t["name"]: t for t in request("alice", alice, "tools/list")}
        assert tools["act_Refund"]["annotations"]["openWorldHint"] and "reconcile" not in tools
        args = plan(1)
        for value in (0, -1, 100001, "22", 1.5, True):
            assert submit(args | dict(amount=value)) == dict(status="unavailable")
        assert submit(args | dict(currency="eur")) == dict(status="unavailable")
        submit(args | dict(destination="http://invalid"), 403)
        assert send("bob", request("bob"), args, "act_Refund")[0] == dict(status="unavailable")
        for amount in (50000, 50001):
            preview = args | dict(amount=amount)
            del preview["idempotency_key"]
            result = send("alice", alice, preview, "preview_Refund")[0]
            assert result["requires_approval"] == (amount > 50000) and result["before"] == dict(
                amount=100000, currency="usd", refunded=0
            )
        assert not Stripe.attempts and not Stripe.gets
        ids = []
        for n in range(1, 8):
            args = plan(n, 50000 if n <= 5 else 60000)
            data = submit(args)
            ids.append(data["approval_id"])
            assert data["status"] == ("refunded" if n <= 5 else "pending"), data
            assert submit(args) == data
            assert submit(args | dict(amount=123)) == dict(status="idempotency_mismatch")
            assert (version(n) == args["expected_version"]) == (n > 5)
        assert len(Stripe.attempts) == 5
        review("lee", "approve", ids[6], 404)
        assert review("priya", "reject", ids[5])["status"] == "rejected"
        Stripe.modes["ch_7"] = "lost"
        assert review("priya", "approve", ids[6])["status"] == "pending_reconciliation"
        assert status(ids[6])["status"] == "pending_reconciliation"
        assert submit(args) == data
        assert submit(plan(7)) == dict(status="conflict")
        inspect_report(ids[6])
        if upgrade:
            sql("INSERT INTO charges VALUES ('south','ch_30',80000,'usd',0)")
            pending = submit(plan(30, 60000))
            assert pending["status"] == "pending"
            receipt = status(ids[0])
            audit = subprocess.check_output([BIN, "audit", "refunds", "north", ids[6]], env=env)
            attempts = len(Stripe.attempts)
        stop()
        if upgrade:
            restore_shared()
            BIN = upgrade
        start()
        alice = request("alice")
        if upgrade:
            assert subprocess.check_output([BIN, "audit", "refunds", "north", ids[6]], env=env) == audit
            for user, amount in (("alice", 100000), ("bob", 80000)):
                row = call(user, request(user), "get", object="Charge", key="ch_30")
                assert json.loads(row)["amount"] == amount
            assert status(pending["approval_id"])["status"] == "pending"
            assert status(ids[0]) == receipt
            assert submit(args) == data and len(Stripe.attempts) == attempts
            assert review("lee", "unsettled") == []
            assert [r["approval_id"] for r in review("priya", "unsettled")] == [ids[6]]
            print("Restored shared approvals, receipt, audit and replay passed")
            return
        assert [r["approval_id"] for r in review("priya", "unsettled")] == [ids[6]]
        assert review("lee", "unsettled") == []
        assert review("sam", "approve", ids[6])["status"] == "already_decided"
        result = reconcile(ids[6])
        assert result["status"] == "refunded" and result["provider_ref"] == "re_6"
        assert status(ids[6])["receipt"] == result["receipt"]
        assert review("priya", "approve", ids[6])["receipt"] == result["receipt"]
        assert len(Stripe.attempts) == len(Stripe.refunds) == 6
        assert sql("SELECT count(*) FROM onto_edits WHERE dataset='refunds'", "log") == "0"
        assert (
            sql("SELECT count(*) FROM onto_approvals WHERE dataset='refunds' AND status='refunded'", "log") == "6"
        )
        assert (
            sql("SELECT count(*) FROM onto_approvals WHERE dataset='refunds' AND status='rejected'", "log") == "1"
        )
        assert (
            sql(
                "SELECT count(distinct context->>'approval_id') FROM onto_audit WHERE context->>'dataset'='refunds'",
                "log",
            )
            == "7"
        )
        audit = subprocess.check_output([BIN, "audit", "refunds", "north", ids[6]], env=env, text=True)
        assert all(s in audit for s in ("alice", "priya", "re_6", result["receipt"]))
        assert all(
            s not in audit for s in (args["idempotency_key"], Stripe.attempts[-1][0], "verified", "sk_test_")
        )
        print("sandbox demo passed: seven intents, six refunds, one rejection")
        Stripe.modes["ch_8"] = "before"
        aid = submit(plan(8))["approval_id"]
        for mode in ("offline", "partial"):
            Stripe.modes["ch_8"] = mode
            assert reconcile(aid)["status"] == "pending_reconciliation"
        assert len(Stripe.attempts) == 7
        Stripe.modes.pop("ch_8")
        assert reconcile(aid)["status"] == "refunded"
        assert Stripe.attempts[-1] == Stripe.attempts[-2]
        Stripe.modes["ch_9"] = "before"
        aid = submit(plan(9))["approval_id"]
        sql(f"UPDATE onto_approvals SET decided_at=clock_timestamp()-interval '23 hours' WHERE id='{aid}'", "log")
        assert reconcile(aid)["status"] == "pending_reconciliation" and len(Stripe.attempts) == 9
        Stripe.modes["ch_10"] = "mismatch"
        data = submit(plan(10))
        assert data["status"] == "pending_reconciliation" and "provider_ref" not in data
        assert reconcile(data["approval_id"])["status"] == "refunded"
        Stripe.modes["ch_11"] = "requires_action"
        data = submit(plan(11))
        assert data["status"] == "requires_action"
        reviewer_cli("cancel", data["approval_id"], True)
        assert status(data["approval_id"])["status"] == "canceled"
        review("priya", "cancel", ids[6], 404)
        Stripe.modes["ch_12"] = "failed"
        assert submit(plan(12))["status"] == "failed"
        Stripe.modes["ch_13"] = "pending"
        data = submit(plan(13))
        assert data["status"] == "pending_reconciliation"
        Stripe.refunds[Stripe.attempts[-1][0]]["status"] = "succeeded"
        reviewer_cli("reconcile", data["approval_id"], True)
        assert status(data["approval_id"])["status"] == "refunded"
        a = plan(14)
        first, second = race(lambda: submit(a), lambda: submit(a))
        assert first["approval_id"] == second["approval_id"]
        assert sum(t[1] == "ch_14" for t in Stripe.attempts) == 1
        a = plan(15)
        b = plan(15)
        first, second = race(lambda: submit(a), lambda: submit(b))
        assert sorted((first["status"], second["status"])) == ["conflict", "refunded"]
        count = len(Stripe.attempts)
        a = plan(16, 60000)
        data = submit(a)
        sql("UPDATE charges SET refunded=50000 WHERE id='ch_16'")
        assert review("priya", "approve", data["approval_id"])["status"] == "stale"
        assert submit(plan(16, 50001))["status"] == "unavailable"
        Stripe.charges["ch_17"]["metadata"]["onto_tenant"] = "south"
        assert submit(plan(17)) == dict(status="unavailable")
        Stripe.charges["ch_18"]["amount_refunded"] = 90000
        assert submit(plan(18)) == dict(status="unavailable")
        assert len(Stripe.attempts) == count
        a = plan(19)
        sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
        submit(a, 503)
        sql("ALTER TABLE unavailable RENAME TO onto_audit", "log")
        assert len(Stripe.attempts) == count
        Stripe.modes["ch_19"] = "audit"
        submit(a, 503)
        sql("ALTER TABLE unavailable RENAME TO onto_audit", "log")
        retry = submit(a)
        assert retry["status"] == "pending_reconciliation"
        assert reconcile(retry["approval_id"])["status"] == "refunded"
        assert len(Stripe.attempts) == count + 1
        Stripe.modes["ch_20"] = "before"
        aid = submit(plan(20))["approval_id"]
        reload_policy(policy.replace("amount > 50000", "false"))
        alice = request("alice")
        assert reconcile(aid)["status"] == "pending_reconciliation"
        assert submit(plan(21, 50001))["status"] == "pending"
        assert len(Stripe.attempts) == count + 2
        # Neither an expired decision nor a changed provider balance can send a refund.
        aid = submit(plan(22, 60000))["approval_id"]
        sql(f"UPDATE onto_approvals SET expires_at=clock_timestamp() WHERE id='{aid}'", "log")
        gets = len(Stripe.gets)
        assert review("priya", "approve", aid)["status"] == "expired"
        assert len(Stripe.gets) == gets
        aid = submit(plan(23, 60000))["approval_id"]
        Stripe.charges["ch_23"]["amount_refunded"] = 50000
        assert review("priya", "approve", aid)["status"] == "stale"
        assert len(Stripe.attempts) == count + 2
        # A stale local mirror must be refreshed before a second partial refund.
        assert submit(plan(1, 50000)) == dict(status="unavailable")
        sql("UPDATE charges SET refunded=50000 WHERE id='ch_1'")
        assert submit(plan(1, 50000))["status"] == "refunded"
        assert Stripe.charges["ch_1"]["amount_refunded"] == 100000
        # Multiple reviewers racing to reconcile can only retry one original provider key.
        Stripe.modes["ch_24"] = "before"
        aid = submit(plan(24))["approval_id"]
        x, y = race(lambda: reconcile(aid), lambda: review("sam", "reconcile", aid))
        assert x["receipt"] == y["receipt"] and x["status"] == y["status"] == "refunded"
        assert len([t for t in Stripe.attempts if t[1] == "ch_24"]) == 2
        assert Stripe.attempts[-1] == Stripe.attempts[-2]
        print("sandbox recovery passed")
    finally:
        stripe.shutdown()
        stripe.server_close()


@contextmanager
def fixture(binary, tmp):
    global BIN, issuer, tls, port, yaml, config, env
    BIN = Path(binary).resolve()
    original = Path.cwd()
    os.chdir(tmp)
    certs()
    # Eight proxy clients and their introspection requests share the test listener.
    class TestServer(ThreadingHTTPServer):
        request_queue_size = 32

    httpd = TestServer(("127.0.0.1", 0), Issuer)
    issuer = f"https://localhost:{httpd.server_port}"
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain("server.crt", "server.key")
    httpd.socket = tls.wrap_socket(httpd.socket, server_side=True)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    subprocess.run(["initdb", "-D", "pg", "-U", "onto", "-A", "trust"], check=True, stdout=subprocess.DEVNULL)
    opts = f"-h 127.0.0.1 -k '{tmp}' -p {port} -c log_connections=on -c ssl=on -c ssl_cert_file={tmp}/server.crt -c ssl_key_file={tmp}/server.key"
    subprocess.run(["pg_ctl", "-D", "pg", "-o", opts, "-l", "pg.log", "start"], check=True)
    try:
        for db in ("crm", "log"):
            sql("CREATE DATABASE " + db, "postgres")
        sql("""CREATE ROLE reader LOGIN;
            CREATE TABLE orders(tenant_id text, id int, customer_id int, amount int, owner_id text, PRIMARY KEY(tenant_id,id));
            INSERT INTO orders VALUES ('north',42,7,100,'alice'),('south',42,7,900,'bob'),('south',99,7,50,'bob');
            CREATE TABLE customers(tenant_id text, id int, name text, email text);
            INSERT INTO customers VALUES ('north',7,'Ana','a@example.org'),('south',7,'Bob','b@example.org'),(NULL,7,'Null',NULL);
            GRANT SELECT ON orders, customers TO reader""")
        Path("customers.csv").write_text(
            "tenant_id,id,name,email\nnorth,7,Ana,a@example.org\nsouth,7,Bob,b@example.org\nsouth,8,Foreign,f@example.org\n,7,Null,n@example.org\n"
        )
        Path("customers.json").write_text(
            "".join(
                json.dumps(dict(tenant_id=t, id=7, name=n, email=e)) + "\n"
                for t, n, e in [
                    ("north", "Ana", "a@example.org"),
                    ("south", "Bob", "b@example.org"),
                    (None, "Null", "n@example.org"),
                ]
            )
        )
        Path("customers.parquet").write_bytes((ROOT / "tests/customers.parquet").read_bytes())
        yaml = (SPECS / "security.md").read_text().split("```yaml\n")[1].split("```")[0]
        yaml = yaml.replace("https://identity.example.com", issuer).replace(
            "postgres://crm/public/customers", "customers.csv"
        )
        yaml = yaml.replace("Totals.*", "Totals.*, Nested.*").replace(
            "objects:",
            """    - { subject: eve, client_id: sales-bot, tenant: north, purpose: sales }
objects:
  Nested:
    sql: SELECT * FROM totals
    key: customer_id
    properties: {customer_id: {}, total: {}}""",
        )
        config = Path("ontology.yaml")
        config.write_text(yaml)
        suffix = f"?sslmode=verify-full&sslrootcert={tmp}/ca.crt"
        env = dict(
            PATH=os.environ["PATH"],
            ONTO_LISTEN="127.0.0.1:0",
            ONTO_OAUTH_CA=tmp + "/ca.crt",
            ONTO_OAUTH_CLIENT_ID="app",
            ONTO_OAUTH_CLIENT_SECRET="secret",
            DATABASE_URL=f"postgres://onto@localhost:{port}/log" + suffix,
            CRM_DATABASE_URL=f"postgres://reader@localhost:{port}/crm" + suffix,
        )

        yield opts
    finally:
        httpd.shutdown()
        subprocess.run(["pg_ctl", "-D", "pg", "stop"], check=True)
        os.chdir(original)


if __name__ == "__main__":
    upgrade = Path(sys.argv[3]).resolve() if sys.argv[2:3] == ["--upgrade-to"] else None
    with tempfile.TemporaryDirectory() as tmp, fixture(sys.argv[1], tmp) as opts:
        def rejected(settings):
            p = subprocess.run([BIN, "serve"], env=settings, capture_output=True, timeout=12)
            assert p.returncode != 0 and b"panicked" not in p.stderr, p.stderr

        def doctor(expected, address, mode="--connect", **changes):
            settings = env | {"ONTO_LISTEN": f"127.0.0.1:{address}"} | changes
            p = subprocess.run([BIN, "doctor", mode], env=settings, capture_output=True, text=True, timeout=25)
            assert p.returncode == expected and "secret" not in p.stdout + p.stderr, p
            return p.stdout

        for key in ("ONTO_MAX_IN_FLIGHT", "ONTO_QUERY_TIMEOUT_MS", "ONTO_QUERY_MEMORY_MIB",
                    "ONTO_MAX_RESULT_ROWS", "ONTO_MAX_RESULT_BYTES", "ONTO_SHUTDOWN_TIMEOUT_MS"):
            for cmd in ("serve", "doctor"):
                result = subprocess.run([BIN, cmd], env=env | {key: "sentinel-value"}, timeout=15,
                                        text=True, capture_output=True)
                assert result.returncode and key in result.stderr + result.stdout
                assert "sentinel-value" not in result.stderr + result.stdout
        initial = doctor(1, 0)
        assert "FAIL edit database" in initial
        if not upgrade:
            assert "No shared edit tables" in initial
            sql("REVOKE CREATE ON SCHEMA public FROM PUBLIC", "log")
            reader = env["DATABASE_URL"].replace("onto@", "reader@")
            assert "CREATE privilege" in doctor(1, 0, "--preflight", DATABASE_URL=reader)
            absent = env["DATABASE_URL"].replace("/log?", "/missing?")
            assert "connectivity" in doctor(1, 0, "--preflight", DATABASE_URL=absent)
        assert "FAIL Order schema" in doctor(1, 0, CRM_DATABASE_URL=env["CRM_DATABASE_URL"].replace("reader@", "onto@"))
        assert sql("SELECT to_regclass('onto_policy')", "log") == ""
        rejected(env | {"DATABASE_URL": env["DATABASE_URL"].replace("/log?", "/crm?")})
        assert sql("SELECT to_regclass('onto_edits')") == ""
        history = subprocess.run(
            [BIN, "history", "sales-prod", "north", "Order", "42"], env=env, capture_output=True
        )
        assert history.returncode != 0 and sql("SELECT to_regclass('onto_edits')", "log") == ""
        sql("CREATE TABLE edits(id int); INSERT INTO edits VALUES (1)", "log")
        for var in ("DATABASE_URL", "CRM_DATABASE_URL"):
            for bad in (
                env[var].replace("localhost", "127.0.0.1"),
                env[var].split("&")[0],
                env[var].replace("verify-full", "prefer"),
            ):
                rejected(env | {var: bad})
        for args in (["query", "sales", "SELECT 1"], ["mcp", "sales"], ["history", "Order", "42"]):
            assert subprocess.run([BIN, *args], env=env, capture_output=True, timeout=5).returncode != 0
        sql(
            """CREATE TABLE onto_edits(id bigserial PRIMARY KEY, ts timestamptz NOT NULL DEFAULT now(),
            dataset text NOT NULL, tenant text NOT NULL, object text NOT NULL, key text NOT NULL,
            context jsonb NOT NULL, action text NOT NULL, reason text NOT NULL, before jsonb NOT NULL, after jsonb NOT NULL);
            INSERT INTO onto_edits(dataset,tenant,object,key,context,action,reason,before,after)
            VALUES ('upgrade','north','Order','42','{}','CorrectAmount','old','{"amount":100}','{"amount":115}')""",
            "log",
        )
        # A broken migration must roll back all DDL and leave the old overlay readable.
        sql("CREATE TABLE onto_versions(broken text)", "log")
        if not upgrade:
            assert "Incomplete edit schema" in doctor(1, 0, "--preflight")
        rejected(env)
        assert (
            sql(
                "SELECT count(*) FROM information_schema.columns WHERE table_name='onto_edits' AND column_name='retry'",
                "log",
            )
            == "0"
        )
        sql("DROP TABLE onto_versions", "log")
        tcp = env
        env = tcp.copy()
        for var in ("DATABASE_URL", "CRM_DATABASE_URL"):
            env[var] = tcp[var].split("?")[0] + "?host=" + tmp
        try:
            start()
            telemetry()
        finally:
            stop()
        env = tcp
        if not upgrade:
            sql("GRANT CREATE ON SCHEMA public TO reader", "log")
            assert "table owner" in doctor(1, 0, "--preflight", DATABASE_URL=reader)
            sql("REVOKE CREATE ON SCHEMA public FROM reader", "log")
            sql("ALTER TABLE onto_versions RENAME COLUMN initial TO broken", "log")
            assert "onto_versions.initial" in doctor(1, 0, "--preflight")
            sql("ALTER TABLE onto_versions RENAME COLUMN broken TO initial", "log")
            sql("ALTER TABLE onto_audit ALTER COLUMN outcome TYPE varchar", "log")
            assert "onto_audit.outcome" in doctor(1, 0, "--preflight")
            sql("ALTER TABLE onto_audit ALTER COLUMN outcome TYPE text", "log")
            project_reload(doctor)
        budgets()
        try:
            start()
            count = sql("SELECT count(*) FROM onto_audit", "log")
            assert "PASS readyz" in doctor(0, listen)
            assert sql("SELECT count(*) FROM onto_audit", "log") == count
            bad = yaml.replace("SELECT * FROM totals", "SELECT * FROM absent_secret")
            if not upgrade:
                sid = request("alice")
                generation = sql("SELECT generation FROM onto_policy", "log")
                config.write_text(bad)
                assert "FAIL Nested" in doctor(1, listen)
                assert "FAIL Nested" in doctor(1, 0, "--preflight")
                assert sql("SELECT generation FROM onto_policy", "log") == generation
                request("alice", sid, "ping", full=True)
                probe("/readyz", 200)
            reload_policy(bad, False)
            assert "FAIL readyz" in doctor(1, listen)
            if not upgrade:
                raw = Path("service.log").read_text()
                assert "Nested: check derived SQL" in raw and "absent_secret" not in raw
                config.write_text(yaml)
                assert "PASS candidate plan" in doctor(0, 0, "--preflight")
                probe("/readyz", 503)
            reload_policy(yaml)
            assert "PASS readyz" in doctor(0, listen)
            if not upgrade:
                workspaces()
                source_acl()
            exercise()
            if not upgrade:
                def monitor(name, command, expected):
                    result = subprocess.run([ROOT / "deploy/monitor.sh", ".", name, *command],
                                            env=env, capture_output=True, timeout=15)
                    assert (result.returncode == 0) == expected, result
                    lines = Path(f"onto_{name}.prom").read_text().splitlines()
                    assert lines[0] == f'onto_check_success{{check="{name}"}} {int(expected)}'
                    return int(lines[2].split()[-1])

                args = [BIN, "projection"]
                scope = ["sales-prod", "north"]
                check = [*args, "check", *scope]
                all_tenants = [*args, "check", "--all-tenants"]
                assert monitor("orders_projection", all_tenants, True) > 0
                assert subprocess.run([*args, "rebuild", "--all-tenants"], env=env, capture_output=True).returncode
                active = config.read_text()
                config.write_text(active.replace("sales-prod", "sales-typo"))
                assert "active policy" in doctor(1, listen)
                monitor("orders_projection", all_tenants, False)
                assert "PASS candidate plan" in doctor(0, 0, "--preflight")
                config.write_text(active + "\n")
                monitor("projection_north", check, False)
                config.write_text(active)
                last = monitor("projection_north", check, True)
                assert last > 0
                sql("DELETE FROM onto_current_edits WHERE dataset='sales-prod' AND tenant='north'", "log")
                sql("INSERT INTO onto_current_edits VALUES ('sales-prod','other','Order','42','amount','10',1)", "log")
                assert monitor("projection_north", check, False) == last
                for target in [["wrong", "north"], []]:
                    assert subprocess.run([*args, "check", *target], env=env, capture_output=True).returncode
                subprocess.run([*args, "rebuild", *scope], env=env, check=True)
                assert monitor("projection_north", check, True) >= last
                assert sql("SELECT count(*) FROM onto_current_edits WHERE tenant='other'", "log") == "1"
                monitor("orders_projection", all_tenants, False)
                sql("DELETE FROM onto_current_edits WHERE tenant='other'", "log")
                monitor("orders_projection", all_tenants, True)
            reliable_edits()
            approvals()
            sandbox(upgrade)
            if upgrade:
                sys.exit(0)
            assert sql("SELECT * FROM edits", "log") == "1"
        finally:
            stop()
        subprocess.run(
            ["pg_ctl", "-D", "pg", "-o", opts.replace("server.crt", "expired.crt"), "-l", "pg.log", "restart"],
            check=True,
        )
        # Use the socket on the other path so each TLS failure is independent.
        for var in ("DATABASE_URL", "CRM_DATABASE_URL"):
            rejected(env | {var: env[var].split("?")[0] + "?host=" + tmp})
        print("shared service passed")
