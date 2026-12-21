"""Optional smoke checks against installed clients. No model requests or persistent registrations."""

import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()


def codex(d, env):
    (d / "config.toml").write_text(f"""[mcp_servers.onto]
command = {json.dumps(str(binary))}
args = ["mcp","staff"]
env = {{ ONTO_DIR = {json.dumps(str(d))} }}
""")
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
        assert "act_Fix" in server["tools"] and "act_Hidden" not in server["tools"]
        item = json.loads(tool("get", object="Item", key="1")["content"][0]["text"])
        assert item["amount"] == "100" and "secret" not in item
        assert tool("act_Hidden", key="1", amount=300, reason="test")["isError"]
        assert tool("act_Fix", key="1", amount=0, reason="test")["isError"]
        assert not tool("act_Fix", key="1", amount=250, reason="test")["isError"]
        history = json.loads(subprocess.check_output([binary, "history", "Item", "1"], cwd=d, env=env))
        assert len(history) == 1 and history[0]["after"]["amount"] == 250
        print("Codex stdio discovery, read, denial, rule and persisted edit passed")
    finally:
        p.terminate()
        p.wait(timeout=10)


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
    if client == "codex":
        signal.signal(signal.SIGALRM, signal.default_int_handler)
        signal.alarm(60)
        codex(d, env)
    else:
        subprocess.run(["claude", "mcp", "add", "onto", "--", binary, "mcp", "staff"], cwd=d, env=env, check=True)
        status = subprocess.check_output(["claude", "mcp", "get", "onto"], cwd=d, env=env, text=True, timeout=30)
        assert "Connected" in status, "Claude Code did not confirm connection"
        print("Claude Code stdio connection passed")
