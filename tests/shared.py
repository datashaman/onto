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
BIN = Path(sys.argv[1]).resolve()
RESOURCE = "https://onto.example.com/mcp"
pause = threading.Barrier(3)
resume = threading.Event()
invalid = set()


class Issuer(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path == "/approvals":
            conn = http.client.HTTPConnection("127.0.0.1", listen, timeout=15)
            conn.request(
                "POST",
                self.path,
                self.rfile.read(int(self.headers["Content-Length"])),
                {"Authorization": self.headers["Authorization"], "Content-Type": "application/json"},
            )
            response = conn.getresponse()
            body = response.read()
            self.send_response(response.status)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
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


def request(token, sid=None, method="initialize", params=None, status=200, *, full=False):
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
    if status == 401:
        assert "resource_metadata" in r.headers["WWW-Authenticate"]
    if status != 200:
        return
    if method == "initialize":
        new_sid = r.headers["Mcp-Session-Id"]
        request(token, new_sid, "notifications/initialized", status=202)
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


def approvals():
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
    start()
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
            request("alice")
        finally:
            stop()
        env = tcp
        try:
            start()
            exercise()
            reliable_edits()
            approvals()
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
