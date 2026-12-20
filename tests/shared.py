"""Black-box checks for onto serve. Requires OpenSSL and PostgreSQL tools on PATH."""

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
BIN = Path(sys.argv[1]).resolve()
RESOURCE = "https://onto.example.com/mcp"
pause = threading.Barrier(3)
resume = threading.Event()
invalid = set()


class Issuer(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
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


def request(token, sid=None, method="initialize", params=None, status=200):
    c = http.client.HTTPConnection("127.0.0.1", listen, timeout=15)
    headers = {"Content-Type": "application/json"}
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
    c.request("POST", "/mcp", json.dumps(payload), headers)
    r = c.getresponse()
    body = r.read()
    if status == "denied":
        assert r.status == 200 and json.loads(body)["result"]["isError"], body
        return
    assert r.status == status, (method, status, r.status, body)
    if status == 401:
        assert "resource_metadata" in r.headers["WWW-Authenticate"]
    if status != 200:
        return
    if method == "initialize":
        new_sid = r.headers["Mcp-Session-Id"]
        request(token, new_sid, "notifications/initialized", status=202)
        return new_sid
    result = json.loads(body)["result"]
    if method == "tools/list":
        return result["tools"]
    return result["content"][0]["text"]


def call(token, sid, name, status=200, **args):
    return request(token, sid, "tools/call", dict(name=name, arguments=args), status)


def reload_policy(content, success=True):
    config.write_text(content)
    process.send_signal(signal.SIGHUP)
    wait_for("policy activated" if success else "service blocked")


def wait_for(marker):
    import select

    end = time.monotonic() + 12
    lines = []
    while time.monotonic() < end:
        if not select.select([process.stderr], [], [], 1)[0]:
            continue
        line = process.stderr.readline()
        if not line:
            break
        lines.append(line)
        if marker in line:
            return line
    raise AssertionError((marker, lines))


def start():
    global process, listen
    process = subprocess.Popen([BIN, "serve"], env=env, stderr=subprocess.PIPE, text=True)
    listen = int(wait_for("listening on").strip().split(":")[-1])


def stop():
    process.terminate()
    process.wait(timeout=10)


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
    call("alice", alice, "query", 403, tenant="south", sql="SELECT 1")
    call("alice", alice, "get", 400, object="Order")
    call("alice", alice, "get", 400, object="Order", key=42)
    invalid.add("alice")
    request("alice", alice, "tools/list", status=401)
    invalid.clear()
    assert source_calls() == initial
    call("alice", alice, "query", "denied", sql="EXPLAIN SELECT * FROM customer")

    def order(user, session, key="42", status=200):
        return call(user, session, "get", status, object="Order", key=key, justification="contact")

    def edit(user, sid, key="42", status=200):
        return call(user, sid, "act_CorrectAmount", status, key=key, reason="verified", amount=125)

    def total(user, sid):
        return json.loads(call(user, sid, "get", object="Nested", key="7"))["total"]

    with ThreadPoolExecutor() as pool:
        a = pool.submit(total, "alice", alice)
        assert total("bob", bob) == 950 and a.result() == 100
    order("alice", alice, "99", "denied")
    edit("alice", alice, "99", "denied")
    assert sql("SELECT count(*) FROM onto_edits", "log") == "0"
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
    assert "recorded" in edit("alice", alice)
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
    edit("alice", alice, status=403)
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
    assert "a@example.org" in order("alice", alice)
    assert sql("SELECT count(*) FROM onto_audit WHERE 'Customer.email'=ANY(identifiers)", "log") == "1"
    assert "secret" not in sql("SELECT string_agg(context::text, ',') FROM onto_audit", "log")
    sql("ALTER TABLE onto_audit RENAME TO unavailable", "log")
    request("alice", status=503)
    order("alice", alice, status=503)
    edit("alice", alice, status=503)
    assert sql("SELECT count(*) FROM onto_edits", "log") == "2"


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    certs()
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Issuer)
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
        yaml = (ROOT / "SECURITY-SPEC.md").read_text().split("```yaml\n")[1].split("```")[0]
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

        def rejected(settings):
            p = subprocess.run([BIN, "serve"], env=settings, capture_output=True, timeout=12)
            assert p.returncode != 0 and b"panicked" not in p.stderr, p.stderr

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
        tcp = env
        env = tcp.copy()
        for var in ("DATABASE_URL", "CRM_DATABASE_URL"):
            env[var] = tcp[var].split("?")[0] + "?host=" + tmp
        try:
            start()
            request("alice")
        finally:
            stop()
        env = tcp
        try:
            start()
            exercise()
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
    finally:
        httpd.shutdown()
        subprocess.run(["pg_ctl", "-D", "pg", "stop"], check=True)
        os.chdir(ROOT)
