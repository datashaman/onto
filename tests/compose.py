"""Linux smoke test with disposable Compose resources and a private HTTPS issuer."""

import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import ssl
import subprocess
import tempfile
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]


def compose(*args, check=True):
    return subprocess.run(["docker", "compose", *args], check=check).returncode


def wait_ready(expected=True):
    for _ in range(30):
        code = subprocess.check_output(
            [
                "docker",
                "compose",
                "exec",
                "-T",
                "onto",
                "curl",
                "-sS",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--max-time",
                "4",
                "http://127.0.0.1:8080/readyz",
            ],
            text=True,
        )
        if code == ("200" if expected else "503"):
            result = subprocess.run([ROOT / "deploy/monitor.sh", ".", "ready",
                                     "docker", "compose", "exec", "-T", "onto", "curl", "-fsS",
                                     "--max-time", "5", "http://127.0.0.1:8080/readyz"])
            assert (result.returncode == 0) == expected
            assert f'onto_check_success{{check="ready"}} {int(expected)}' in Path("onto_ready.prom").read_text()
            return
        time.sleep(1)
    raise AssertionError("unexpected readiness")


def request(path, token="", body=None, sid=None, status=200):
    conn = http.client.HTTPSConnection(
        "localhost", 8443, timeout=10, context=ssl.create_default_context(cafile="ca.crt")
    )
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + token}
    if sid:
        headers["Mcp-Session-Id"] = sid
    for attempt in range(20):
        try:
            conn.connect()
            break
        except (ConnectionRefusedError, ConnectionResetError, ssl.SSLEOFError):
            if attempt == 19:
                raise
            time.sleep(0.25)
    conn.request("GET" if body is None else "POST", path, json.dumps(body) if body else None, headers)
    res = conn.getresponse()
    data = res.read()
    assert res.status == status, (path, res.status, data)
    return res.headers.get("Mcp-Session-Id"), json.loads(data) if data and status == 200 else None


def exercise():
    containers = subprocess.check_output(["docker", "compose", "ps", "-q"], text=True).split()
    for container in json.loads(subprocess.check_output(["docker", "inspect", *containers])):
        for port, bindings in (container["NetworkSettings"]["Ports"] or {}).items():
            if bindings:
                assert port == "8443/tcp" and bindings == [{"HostIp": "127.0.0.1", "HostPort": "8443"}]
    request("/readyz", status=404)
    request("/livez", status=404)
    request("/metrics", status=404)
    request("/.well-known/oauth-protected-resource/mcp")
    init = dict(
        jsonrpc="2.0",
        id=1,
        method="initialize",
        params=dict(protocolVersion="2025-11-25", capabilities={}, clientInfo=dict(name="compose", version="1")),
    )
    request("/mcp", "invalid", init, status=401)
    sid, _ = request("/mcp", "alice", init)
    assert sid
    request("/mcp", "alice", dict(jsonrpc="2.0", method="notifications/initialized"), sid, 202)

    def tool(name, **args):
        rpc = dict(jsonrpc="2.0", id=2, method="tools/call", params=dict(name=name, arguments=args))
        return request("/mcp", "alice", rpc, sid)[1]["result"]

    version = tool("get", object="Order", key="42")["_meta"]["onto/recordVersion"]
    pending = tool(
        "act_CorrectAmount",
        key="42",
        amount=60000,
        reason="verified",
        expected_version=version,
        idempotency_key=str(uuid4()),
    )["structuredContent"]
    assert pending["status"] == "pending"
    compose("stop", "db")
    wait_ready(False)
    compose("start", "db")
    wait_ready()
    config = Path("project/current/ontology.yaml")
    original = config.read_text()
    for content, ready in [("invalid", False), (original, True)]:
        config.write_text(content)
        compose("kill", "-s", "HUP", "onto")
        wait_ready(ready)
        compose("exec", "-T", "onto", "curl", "-fsS", "http://127.0.0.1:8080/livez")
    compose("down")
    compose("up", "--wait", "--wait-timeout", "120")
    _, rows = request("/approvals", "priya", dict(operation="list"))
    assert rows[0]["approval_id"] == pending["approval_id"]
    _, decision = request("/approvals", "priya", dict(operation="approve", approval_id=pending["approval_id"]))
    assert decision["status"] == "recorded"

    candidate = Path("project/releases/next")
    candidate.mkdir()
    (candidate / "ontology.yaml").write_text(original.replace("objects:", """objects:
  Region:
    source: regions.csv
    key: id
    tenant_key: tenant_id
    properties: {id: {}, name: {}}""").replace("[Order.*]", "[Order.*, Region.*]"))
    assert subprocess.run(["./promote.sh", "next"]).returncode != 0
    assert os.readlink("project/current") == "releases/initial"
    wait_ready()
    (candidate / "regions.csv").write_text("tenant_id,id,name\nnorth,1,North\nsouth,1,South\n")
    for release in ("next", "initial"):
        subprocess.run(["./promote.sh", release], check=True, timeout=90)
        assert os.readlink("project/current") == "releases/" + release
        sid, _ = request("/mcp", "alice", init)
        request("/mcp", "alice", dict(jsonrpc="2.0", method="notifications/initialized"), sid, 202)
        description = json.loads(tool("describe")["content"][0]["text"])
        assert ("Region" in description["objects"]) == (release == "next")
        if release == "next":
            row = tool("get", object="Region", key="1")
            assert json.loads(row["content"][0]["text"])["name"] == "North"


def setup():
    Path("target/debug").mkdir(parents=True)
    os.link(ROOT / "target/debug/onto", "target/debug/onto")
    Path("deploy").mkdir()
    for name in ("compose.yaml", "Dockerfile", "Dockerfile.dockerignore", "start.sh", "promote.sh", "nginx.conf", "init.sh", "ontology.yaml"):
        shutil.copy(ROOT / "deploy" / name, "deploy")
    os.chdir("deploy")
    Path("private").mkdir(mode=0o700)
    Path("project/releases/initial").mkdir(parents=True)
    Path("project/current").symlink_to("releases/initial")
    os.environ["ONTO_PROJECT_DIR"] = "/project/current"
    Path("private/bootstrap").write_text(secrets.token_hex())
    Path("private/client_id").write_text("app")
    Path("private/client_secret").write_text("secret")
    Path("project/current/ontology.yaml").write_text(
        Path("ontology.yaml").read_text().replace("identity.example.com", "issuer")
    )
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=Test CA",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
            "-addext",
            "subjectKeyIdentifier=hash",
            "-keyout",
            "ca.key",
            "-out",
            "ca.crt",
        ],
        check=True,
    )
    subprocess.run(
        [
            "openssl",
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-keyout",
            "private/server.key",
            "-out",
            "server.csr",
        ],
        check=True,
    )
    Path("san").write_text("subjectAltName=DNS:localhost,DNS:issuer\nauthorityKeyIdentifier=keyid\n")
    subprocess.run(
        [
            "openssl",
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
            "1",
            "-extfile",
            "san",
            "-out",
            "private/server.crt",
        ],
        check=True,
    )
    shutil.copy("ca.crt", "project/oauth-ca.pem")
    Path("compose.override.yaml").write_text("""services:
  onto:
    build:
      args: {BUILD: tested}
  issuer:
    image: nginx:stable-alpine-slim
    secrets: [tls_key, tls_cert]
    volumes: ["./issuer.conf:/etc/nginx/conf.d/default.conf:ro"]
""")
    # Different tokens select fixed identities. Only the disposable test network can reach this endpoint.
    claims = []
    for token, client in [("alice", "sales-bot"), ("priya", "review-cli")]:
        data = dict(
            active=True,
            iss="https://issuer",
            aud="https://localhost:8443/mcp",
            sub=token,
            client_id=client,
            exp=int(time.time()) + 1800,
            scope="onto:use onto:review",
        )
        claims.append(f"token={token} '{json.dumps(data)}';")
    Path("issuer.conf").write_text(
        """
map $request_body $claims {
    default '{"active":false}';
    """
        + "\n".join(claims)
        + """
}
server {
    listen 443 ssl;
    ssl_certificate /run/secrets/tls_cert;
    ssl_certificate_key /run/secrets/tls_key;
    access_log off;
    location /introspect { proxy_set_header X-Claims $claims; proxy_pass http://127.0.0.1:9000; }
}
server {
    listen 127.0.0.1:9000;
    access_log off;
    location / { return 200 $http_x_claims; }
}
"""
    )


with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
    os.chdir(tmp)
    os.environ["COMPOSE_PROJECT_NAME"] = "onto-test-" + uuid4().hex
    os.environ["COMPOSE_FILE"] = "compose.yaml:compose.override.yaml"
    setup()
    try:
        compose("up", "--build", "--wait", "--wait-timeout", "120")
        exercise()
    except Exception:
        compose("logs", check=False)
        raise
    finally:
        compose("down", "-v", "--rmi", "local")
        os.chdir(ROOT)
