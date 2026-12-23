"""Optional smoke checks against installed clients. No model requests or persistent registrations."""

from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
from urllib.parse import urlsplit
import signal
import shlex
from local import serve
import subprocess
import sys
import tempfile

import shared as s

binary = Path(sys.argv[1]).resolve()


def codex(d, env, reconnect=False, local_config=None):
    config = (
        f'url = "{s.issuer}/mcp"\nbearer_token_env_var = "ONTO_TEST_TOKEN"\n'
        if http
        else f"""command = {json.dumps(str(binary))}
args = ["mcp","staff"]
env = {{ ONTO_DIR = {json.dumps(str(d))} }}
"""
    )
    (d / "config.toml").write_text(local_config or "[mcp_servers.onto]\n" + config)
    p = subprocess.Popen(["codex", "app-server"], cwd=d, env=env, stdin=-1, stdout=-1, text=True)

    def rpc(method, **params):
        print(json.dumps(dict(id=1, method=method, params=params)), file=p.stdin, flush=True)
        for line in p.stdout:
            response = json.loads(line)
            if response.get("id") == 1:
                assert "result" in response, method
                return response["result"]
        raise AssertionError(method)

    def tool(name, **arguments):
        return rpc("mcpServer/tool/call", threadId=tid, server="onto", tool=name, arguments=arguments)

    try:
        rpc("initialize", clientInfo=dict(name="onto_check", version="1"), capabilities=dict(experimentalApi=True))
        print('{"method":"initialized"}', file=p.stdin, flush=True)
        tid = rpc("thread/start", ephemeral=True, cwd=str(d))["thread"]["id"]
        server = rpc("mcpServerStatus/list", threadId=tid, serverName="onto")["data"][0]
        if reconnect and not http:
            row = json.loads(tool("get", object="Item", key="1")["content"][0]["text"])
            assert row["amount"] == "250" and "secret" not in row
            print("Codex reconnect and persisted edit passed")
            return
        if reconnect:
            row = json.loads(tool("get", object="Order", key="42")["content"][0]["text"])
            assert row["amount"] == 60000 and "name" not in row["customer"]
            print("Codex HTTP reconnect and revoked field passed")
            return
        if http:
            return http_checks(server, tool)
        assert "act_Fix" in server["tools"] and "act_Hidden" not in server["tools"]
        item = json.loads(tool("get", object="Item", key="1")["content"][0]["text"])
        assert item["amount"] == "100" and "secret" not in item
        if local_config:
            assert tool("get", object="Item", key="missing")["isError"]
            assert "confirm_Fix" in server["tools"] and "preview_Hidden" not in server["tools"]
            preview = tool("preview_Fix", key="1", amount="250", reason="test")

            def history():
                return json.loads(subprocess.check_output([binary, "history", "Item", "1"], cwd=d, env=env))

            def confirm(draft):
                proposal = json.loads(draft["content"][0]["text"])
                assert proposal["status"] == "ready"
                result = tool("confirm_Fix", preview_id=proposal["preview_id"])
                return json.loads(result["content"][0]["text"])["status"]

            assert not history()
            assert confirm(preview) == "recorded"
            assert confirm(preview) == "unavailable" and len(history()) == 1
            stale = tool("preview_Fix", key="1", amount="300", reason="stale")
            assert not tool("act_Fix", key="1", amount="200", reason="competing")["isError"]
            assert confirm(stale) == "conflict" and len(history()) == 2
            print("Codex confirmation, replay and competing edit passed")
        try:
            denied = tool("act_Hidden", key="1", amount="300" if local_config else 300, reason="test")
        except AssertionError as error:
            assert local_config and str(error) == "mcpServer/tool/call"
        else:
            assert denied["isError"]
        assert tool("act_Fix", key="1", amount="0" if local_config else 0, reason="test")["isError"]
        assert not tool("act_Fix", key="1", amount="250" if local_config else 250, reason="test")["isError"]
        edits = json.loads(subprocess.check_output([binary, "history", "Item", "1"], cwd=d, env=env))
        assert len(edits) == (3 if local_config else 1) and edits[-1]["after"]["amount"] == ("250" if local_config else 250)
        print("Codex discovery, read, denial, rule and persisted edit passed")
    finally:
        p.terminate()
        p.wait(timeout=10)


def http_checks(server, tool):
    assert "act_CorrectAmount" in server["tools"]
    item = tool("get", object="Order", key="42")
    row = json.loads(item["content"][0]["text"])
    assert row["amount"] == 100 and "email" not in row["customer"]
    assert tool("get", object="Order", key="99")["isError"]
    assert tool("query", sql="SELECT * FROM (VALUES (1),(2))")["isError"]
    print("Codex HTTP discovery, scoped read, denial and bounded query passed")
    args = s.intent(item["_meta"]["onto/recordVersion"], 60000)
    preview = tool("preview_CorrectAmount", **{k: v for k, v in args.items() if k != "idempotency_key"})
    assert json.loads(preview["content"][0]["text"])["requires_approval"]

    def submit():
        return json.loads(tool("act_CorrectAmount", **args)["content"][0]["text"])

    result = submit()
    aid = result["approval_id"]
    assert result["status"] == "pending" and s.sql("SELECT count(*) FROM onto_edits", "log") == "0"
    s.reviewer_cli("approve", aid, True)
    status = json.loads(tool("approval_status", approval_id=aid)["content"][0]["text"])
    assert status["status"] == "recorded"
    assert submit()["approval_id"] == aid
    assert s.sql("SELECT count(*) FROM onto_edits", "log") == "1"
    stale = tool("act_CorrectAmount", **s.intent(args["expected_version"], 61000))
    assert stale["isError"] and json.loads(stale["content"][0]["text"])["status"] == "conflict"
    s.reload_policy(s.approval_policy().replace("Customer.name, ", ""))
    try:
        expired = tool("get", object="Order", key="42")
    except AssertionError as error:
        assert str(error) == "mcpServer/tool/call"
    else:
        assert expired["isError"]
    assert 'onto_requests_total{operation="authentication",outcome="denied"}' in s.metrics()
    print("Codex HTTP preview, approval, status, replay, stale version and expired session passed")


http = sys.argv[3:] == ["--http"]
with tempfile.TemporaryDirectory() as tmp:
    d = Path(tmp).resolve()
    env = dict(
        PATH=os.environ["PATH"],
        HOME=tmp,
        CODEX_HOME=tmp,
        CLAUDE_CONFIG_DIR=tmp,
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
        USER="test",
    )
    (d / "ontology.yaml").write_text("""objects:
  Item: {source: items.csv, key: id, properties: {id: {}, amount: {}, secret: {}}}
purposes:
  staff: {reads: [Item.id, Item.amount]}
  admin: {reads: [Item.*]}
actions:
  Fix: {on: Item, set: [amount], purposes: [staff], rules: ["amount > 0"]}
  Hidden: {on: Item, set: [amount], purposes: [admin]}
""")
    (d / "items.csv").write_text("id,amount,secret\n1,100,private\n")
    client = sys.argv[2]
    assert client in ("codex", "claude")
    subprocess.run([client, "--version"], cwd=d, env=env, check=True)
    if sys.argv[3:] == ["--local"]:
        signal.signal(signal.SIGALRM, signal.default_int_handler)
        signal.alarm(60)
        for reconnect in (False, True):
            with serve(binary, d, "staff") as (url, token, output, _):
                if reconnect:
                    with closing(HTTPConnection(urlsplit(url).netloc, timeout=5)) as conn:
                        conn.request("POST", "/mcp", "{}", {"Authorization": "Bearer " + env["ONTO_LOCAL_TOKEN"],
                                                            "Content-Type": "application/json"})
                        assert conn.getresponse().status == 401
                env["ONTO_LOCAL_TOKEN"] = token
                if client == "codex":
                    block = "[mcp_servers.onto]" + output.split("[mcp_servers.onto]")[1].split("\n\n")[0]
                    codex(d, env, reconnect=reconnect, local_config=block)
                else:
                    commands = [line for line in output.splitlines() if line.startswith("claude mcp ")]
                    assert [line.split()[2] for line in commands] == ["add-json", "get", "remove"]
                    for line in commands:
                        result = subprocess.run(
                            shlex.split(line), cwd=d, env=env, text=True, capture_output=True, timeout=25
                        )
                        assert result.returncode == 0, "Claude Code local registration failed"
                        assert token not in result.stdout + result.stderr, "Claude Code printed the local credential"
                        if " get " in line:
                            assert "Connected" in result.stdout, "Claude Code local connection failed"
                            print("Claude Code local connection passed")
    elif http:
        with tempfile.TemporaryDirectory() as root, s.fixture(binary, root):
            s.config.write_text(s.approval_policy())
            s.env["ONTO_MAX_RESULT_ROWS"] = "1"
            env.update(
                ONTO_TEST_TOKEN="alice",
                SSL_CERT_FILE=s.env["ONTO_OAUTH_CA"],
                NODE_EXTRA_CA_CERTS=s.env["ONTO_OAUTH_CA"],
            )
            try:
                s.start()
                if client == "codex":
                    signal.signal(signal.SIGALRM, signal.default_int_handler)
                    signal.alarm(60)
                    codex(d, env)
                    codex(d, env, reconnect=True)
                else:
                    subprocess.run(
                        [
                            "claude",
                            "mcp",
                            "add",
                            "--transport",
                            "http",
                            "onto",
                            s.issuer + "/mcp",
                            "--header",
                            "Authorization: Bearer alice",
                        ],
                        cwd=d,
                        env=env,
                        check=True,
                        capture_output=True,
                        timeout=30,
                    )
                    status = subprocess.check_output(
                        ["claude", "mcp", "get", "onto"], cwd=d, env=env, text=True, timeout=30
                    )
                    assert "Connected" in status, "Claude Code did not confirm HTTP connection"
                    print("Claude Code HTTP connection passed")
            finally:
                s.stop()
    elif client == "codex":
        signal.signal(signal.SIGALRM, signal.default_int_handler)
        signal.alarm(60)
        codex(d, env)
        codex(d, env, reconnect=True)
    else:
        subprocess.run(["claude", "mcp", "add", "onto", "--", binary, "mcp", "staff"], cwd=d, env=env, check=True)
        status = subprocess.check_output(["claude", "mcp", "get", "onto"], cwd=d, env=env, text=True, timeout=30)
        assert "Connected" in status, "Claude Code did not confirm connection"
        print("Claude Code stdio connection passed")
