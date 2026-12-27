"""Exercise the cross-source walkthrough with a disposable SQLite or PostgreSQL store."""
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit

from guided import terminal
from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
spec = (ROOT/"docs/specs/cross-source-reconciliation.md").read_text()
yaml = spec.split("```yaml\n")[1].split("```")[0]
env = {"PATH": os.environ["PATH"]}
if "--postgres" in sys.argv:
    env["DATABASE_URL"] = os.environ["TEST_DATABASE_URL"]


def cli(*args, code=0):
    p = subprocess.run([binary, *args], env=env, capture_output=True, text=True, timeout=20)
    assert p.returncode == code, (args, p.stdout, p.stderr)
    assert "panicked" not in p.stderr
    return p.stdout


def post(path, body, sid=None, expected=200):
    c = http.client.HTTPConnection(urlsplit(url).netloc, timeout=12)
    headers = {"Content-Type": "application/json", "Authorization": "Bearer "+token}
    if sid:
        headers["Mcp-Session-Id"] = sid
    c.request("POST", path, json.dumps(body), headers)
    res = c.getresponse()
    data = res.read()
    assert res.status == expected, (body, res.status, data[:200])
    if expected == 200:
        return res.headers.get("Mcp-Session-Id"), json.loads(data)


def session():
    return post("/mcp", dict(jsonrpc="2.0", id=1, method="initialize", params={}))[0]


def tool(name, **args):
    _, result = post("/mcp", dict(jsonrpc="2.0", id=2, method="tools/call",
                                  params=dict(name=name, arguments=args)), sid)
    return json.loads(result["result"]["content"][0]["text"])


def review(operation, client=None, code=200, **args):
    result = post("/reconcile", dict(view="Customer", operation=operation, **args), client or sid, code)
    return result and result[1]


def preview(kind, anchor="C1", client=None, **opts):
    return review("preview", client, revision=review("scan", client)["revision"],
                  action=dict(kind=kind, anchor=anchor, **opts), reason="Checked supplier records")


def decide(*args, **opts):
    result = preview(*args, **opts)
    receipt = review("confirm", decision=result["decision"], acknowledge=result["competing"])
    assert review("confirm", decision=result["decision"], acknowledge=result["competing"]) == receipt
    return result


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    config = Path("ontology.yaml")
    for f, _, body in re.findall(r"cat > (\S+) <<'(\w+)'\n(.*?)\n\2", spec, re.S):
        Path(f).write_text(body+"\n")
    original = {p: p.read_bytes() for p in Path().iterdir()}
    for bad in [yaml.replace("digits", "guess"), yaml.replace("CRM, Billing", "CRM, CRM"),
                yaml.replace("reviewers: [steward]", "reviewers: [support]"),
                yaml.replace("email: {}", "email: {tags: [identifier]}")]:
        config.write_text(bad)
        assert not cli("reconcile", "steward", "Customer", "--json", code=2)
    config.write_text(yaml.replace("  support:", "  wildcard: {reads: ['*']}\n  support:"))
    assert "denied" in cli("explain", "wildcard", "Customer.id")
    config.write_text(yaml.replace("Billing.name, ", ""))
    assert "denied" in cli("explain", "support", "Customer.name")
    config.write_text(yaml)
    Path("prior.yaml").write_text(yaml.replace("reviewers: [steward]", "reviewers: [steward, other]").replace(
        "  support:", "  other: {reads: ['CRM.*', 'Billing.*', 'Contacts.*', 'Customer.*']}\n  support:"))
    diff = json.loads(cli("diff", "--from", "prior.yaml", "--json"))
    assert any(c["kind"] == "identity_review" for c in diff["changes"])
    assert not cli("reconcile", "support", "Customer", "--json", code=2)
    scan = json.loads(cli("reconcile", "steward", "Customer", "--check", "--json", code=1))
    if "--upgrade-to" not in sys.argv:
        decision = dict(revision=scan["revision"], reason="Review", action=dict(
            kind="confirm", anchor="C2", members={"Contacts":"S6"}))
        def submit(flag, body, code):
            result = subprocess.run([binary,"reconcile","steward","Customer",flag], input=json.dumps(body),
                                    capture_output=True, text=True, env=env, timeout=20)
            assert result.returncode == code, result.stderr
            return result.stdout
        assert json.loads(submit("--preview-json",decision,0))["competing"]
        submit("--confirm-json",decision,2)
        submit("--confirm-json",dict(decision,revision="stale",acknowledge=True),2)
    assert scan["counts"] == {"proposed": 1, "ambiguous": 1, "unattached": 1}, scan
    assert "Jane" not in cli("query", "support", "SELECT * FROM customer")
    billing = Path("billing.json")
    contacts = Path("contacts.csv")
    contacts.write_text("id,name,email,phone\nS7,Bridge,jane@old.test,\nS8,Other,,0821234567\n")
    rows = json.loads(cli("reconcile", "steward", "Customer", "--json"))
    assert any(r["key"] == "S7" for r in rows["unattached"])
    config.write_text(yaml.replace("fields: [email]", "fields: [name, email]").replace("[phone], normalize: [digits]", "[name, phone], normalize: [trim, lowercase]"))
    assert not json.loads(cli("reconcile", "steward", "Customer", "--json"))["anchors"][0]["candidates"]
    config.write_text(yaml)
    contacts.write_text(contacts.read_text()+"S8,Other,,0821234567\n")
    assert not cli("reconcile", "steward", "Customer", "--json", code=2)
    contacts.write_bytes(original[contacts])
    env["ONTO_MAX_RESULT_ROWS"] = "3"
    assert not cli("reconcile", "steward", "Customer", "--json", code=2)
    del env["ONTO_MAX_RESULT_ROWS"]
    options = {k: v for k, v in env.items() if k != "PATH"}
    with terminal(binary, ["steward", "Customer", "--review"], "C1\nconfirm\nB7\nS4\nChecked\nn\n",
                  command="reconcile", **options) as (proc, output):
        assert "Confirm this decision" in output and proc.wait(timeout=5) == 0, output
    assert "Jane" not in cli("query", "support", "SELECT * FROM customer")
    with serve(binary, Path.cwd(), "steward", **options) as (url, token, _, _):
        sid = session()
        assert tool("describe")["objects"]["Customer"]["review"]
        if "--browser" in sys.argv:
            subprocess.run(["node", ROOT/"tests/explorer.cjs", "identities", url], input=token,
                           text=True, timeout=70, check=True)
        members = dict(Billing="B7", Contacts="S4")
        shared = preview("confirm", "C2", members={"Contacts": "S6"})
        assert shared["competing"]
        review("confirm", decision=shared["decision"], code=409)
        cancelled = preview("confirm", members=members)
        review("cancel")
        review("confirm", decision=cancelled["decision"], code=409)
        first = preview("confirm", members=members)
        billing.write_text(billing.read_text().replace("120", "160"))
        review("confirm", decision=first["decision"], code=409)
        billing.write_bytes(original[billing])
        other = session()
        race = preview("confirm", members=members, client=other)
        after = decide("confirm", members=members)["after"]
        review("confirm", other, decision=race["decision"], code=409)
        customer = after["id"]
        assert after["fields"]["email"]["state"] == "unresolved"
        assert after["fields"]["balance"]["value"] == 120
        assert after["fields"]["phone"]["state"] == "agreement"
        assert tool("get", object="Customer", key=customer)["name"] == "Jane Smith"
        choice = decide("choose", field="email", source="CRM")
        info = tool("reconcile_provenance", view="Customer", id=customer, field="email")
        assert info["state"] == "chosen" and info["contributors"][0]["source"] == "CRM"
        decide("reverse", key=choice["decision"])
        assert review("scan")["anchors"][0]["output"]["fields"]["email"]["state"] == "unresolved"
        decide("choose", field="email", source="CRM")
        decide("reject", "C2", source="Contacts", key="S6")
        assert review("scan")["anchors"][1]["state"] == "proposed"
        decide("confirm", "C2", members={"Contacts": "S5"})
    if "--upgrade-to" in sys.argv:
        def evidence():
            history = cli("reconcile", "steward", "Customer", "--history", customer, "--json")
            rejected = cli("reconcile", "steward", "Customer", "--history-pair", "C2", "Contacts", "S6", "--json")
            assert json.loads(rejected)["history"]
            with serve(binary, Path.cwd(), "steward", **options) as (endpoint, credential, _, _):
                global url, token, sid
                url, token = endpoint, credential
                sid = session()
                field = tool("reconcile_provenance", view="Customer", id=customer, field="email")
                assert field["state"] == "chosen"
            return json.loads(history), json.loads(rejected), field
        before = evidence()
        binary = Path(sys.argv[sys.argv.index("--upgrade-to") + 1])
        assert evidence() == before
        config.write_text(yaml.replace("Customer.id, Customer.name", "Customer.id"))
        assert "denied" in cli("explain", "support", "Customer.name")
        assert json.loads(cli("get", "support", "Customer", customer)) == {"id": customer}
        config.write_text(yaml)
    contacts.write_text("id,name,email,phone\n"+"\n".join(reversed(original[contacts].decode().splitlines()[1:]))+"\n")
    assert json.loads(cli("get", "steward", "Customer", customer))["balance"] == 120
    contacts.write_bytes(original[contacts])
    assert all(p.read_bytes() == data for p, data in original.items())
    with serve(binary, Path.cwd(), "support", **options) as (url, token, _, _):
        sid = session()
        assert "review" not in tool("describe")["objects"]["Customer"]
        review("scan", code=409)
        assert tool("get", object="Customer", key=customer) == {"id": customer, "name": "Jane Smith"}
    assert len(json.loads(cli("reconcile", "steward", "Customer", "--history", customer, "--json"))["history"]) == 4
    assert json.loads(cli("get", "steward", "Customer", customer))["email"] == "jane@example.test"
    billing.write_text(billing.read_text().replace("120", "160"))
    assert json.loads(cli("get", "steward", "Customer", customer))["balance"] == 160
    billing.write_text(billing.read_text().replace("0821234567", "99999"))
    result = cli("query", "support", "select id,name from customer")
    assert "Sam Lee" in result and "Jane" not in result
    with serve(binary, Path.cwd(), "steward", **options) as (url, token, _, _):
        sid = session()
        assert review("scan")["anchors"][0]["state"] == "needs_review"
        assert decide("detach", source="Billing")["after"]["id"] == customer
        assert decide("detach", source="Contacts")["after"] is None
        assert decide("confirm", members={"Contacts": "S4"})["after"]["id"] == customer
    billing.rename("absent.json")
    assert "Jane Smith" in cli("query", "support", "SELECT name FROM crm")
    assert not cli("reconcile", "steward", "Customer", "--json", code=2)
    Path("absent.json").rename(billing)
    with serve(binary, Path.cwd(), author=True, **options) as (url, token, _, _):
        _, doc = post("/author", {"operation": "open"})
        model = doc["model"]
        model["purposes"]["support"]["reads"].append("Customer.email")
        _, result = post("/author", dict(operation="export", model=model))
        assert "reconciliation:" in result["yaml"] and "reviewers:" in result["yaml"]
    Path("replacement.csv").write_bytes(original[Path("crm.csv")])
    config.write_text(yaml.replace("crm.csv", "replacement.csv").replace("actions: {}", """actions:
  CorrectName: {on: CRM, set: [name], purposes: [steward]}"""))
    with serve(binary, Path.cwd(), "steward", **options) as (url, token, _, _):
        sid = session()
        assert review("scan")["anchors"][0]["state"] == "needs_review"
        replacement = decide("confirm", members={"Contacts": "S4"})["after"]["id"]
        assert replacement != customer
        pending = preview("detach", source="Contacts")
        cli("act", "steward", "CorrectName", "C1", '{"name":"Jane Doe"}', "Verified name")
        review("confirm", decision=pending["decision"], code=409)
        assert tool("get", object="Customer", key=replacement)["name"] == "Jane Doe"
        info = tool("reconcile_provenance", view="Customer", id=replacement, field="name")
        assert info["contributors"] == [{"source": "CRM", "key": "C1", "corrected": True}]
print("Cross-source reconciliation passed")
