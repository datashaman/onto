"""Exercise Author against a scripted chat completions provider without real credentials."""
import http.client
import json
import os
import shutil
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit
from local import ROOT, serve

binary = Path(sys.argv[1]).resolve()
calls = []


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        assert self.path == "/v1/chat/completions"
        assert self.headers["Authorization"] == "Bearer secret"
        assert all(hidden not in body for hidden in [b"secret", b"data/", b"SELECT ", b"price < 100000000", b"private.csv"])
        assert json.loads(body)["response_format"] == {"type": "json_object"}
        messages = json.loads(body)["messages"]
        calls.append(messages)
        prompt = messages[-1]["content"]
        result = {"kind": "question", "text": "Which limit? <img src=x>"}
        if prompt == "wait":
            time.sleep(1)
            return
        if prompt == "dispatch":
            result = {"kind": "proposal", "changes": [
                dict(op="add", path="/purposes/dispatch", value={"reads": [
                    "Listing.listing_id", "Listing.price", "Listing.agent_id", "Agent.agent_id", "Agent.name"]}),
                dict(op="add", path="/actions/SetDispatchPrice", value={
                    "on": "Listing", "set": ["price"], "rules": ["price > 0", "price <= 500000"], "purposes": ["dispatch"]})]}
        if prompt == "revise":
            result = {"kind": "proposal", "changes": [
                dict(op="replace", path="/actions/SetDispatchPrice/rules", value=["price > 0", "price <= 450000"])]}
        if prompt == "new":
            result = {"kind": "proposal", "changes": [dict(op="add", path="/objects/Feed",
                      value={"key": "id", "source": "feed", "properties": {"id": {}}})]}
        if prompt == "private":
            result = {"kind": "proposal", "changes": [dict(op="add", path="/purposes/bad",
                      value={"reads": [], "filters": {"Listing": {"user": "subject"}}})]}
        if prompt == "hidden":
            result = {"kind": "proposal", "changes": [dict(op="remove", path="/actions/CorrectPrice/rules")]}
        if prompt == "overlap":
            result = {"kind": "proposal", "changes": [dict(op="add", path="/purposes/test", value={"reads": []}),
                      dict(op="replace", path="/purposes/test/reads", value=["*"])]}
        if prompt == "throttle":
            self.send_response(429)
            self.end_headers()
            self.wfile.write(b"secret")
            return
        if prompt == "redirect":
            self.send_response(302)
            self.send_header("Location", "/wrong")
            self.end_headers()
            return
        self.send_response(200)
        self.end_headers()
        content = '{"kind":"question","kind":"question","text":"oops"}' if prompt == "duplicate" else json.dumps(result)
        self.wfile.write(json.dumps({"choices": [{"message": {"content": content}}]}).encode())


def post(op, **args):
    conn = http.client.HTTPConnection(urlsplit(url).netloc, timeout=8)
    conn.request("POST", "/author", json.dumps(dict(operation=op, **args)),
                 {"Content-Type": "application/json", "Authorization": "Bearer "+token})
    res = conn.getresponse()
    data = res.read()
    assert res.status == 200 and b"secret" not in data, (res.status, data[:100])
    return json.loads(data)


def ask(doc, prompt):
    args = dict(tab=tab, model=doc, prompt=prompt, include=["objects/Listing", "objects/StreetStats", "actions/CorrectPrice", "actions/SetDispatchPrice", "actions/SetDispatchPrice/rules"],
                history=[], bindings={"feed": "private.csv"})
    prepared = post("prepare", **args)
    assert "messages" in prepared, prepared
    response = post("send", **args, **prepared)
    assert calls[-1] == prepared["messages"]
    count = len(calls)
    assert "error" in post("send", **args, **prepared) and len(calls) == count
    return response


with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = dict(ONTO_AUTHOR_BASE_URL=f"http://127.0.0.1:{server.server_port}/v1",
               ONTO_AUTHOR_MODEL="fixture", ONTO_AUTHOR_API_KEY="secret")
    project = Path(tmp)
    config = project / "ontology.yaml"
    for endpoint in ("http://example.test", "https://user@example.test", "https://example.test/?key=secret"):
        invalid = subprocess.run([binary, "author", "--assist", "--new"], cwd=project, timeout=4,
                                 env=env | {"ONTO_AUTHOR_BASE_URL": endpoint}, capture_output=True)
        assert invalid.returncode == 2 and b"secret" not in invalid.stderr
    config.symlink_to("missing")
    assert subprocess.run([binary, "author", "--assist", "--new"], cwd=project, env=env,
                          capture_output=True, timeout=4).returncode == 2
    config.unlink()
    for new in (True, False):
        if not new:
            config.write_bytes((ROOT/"examples/listings/ontology.yaml").read_bytes())
        with serve(binary, project, "--assist", *(["--new"] if new else []), author=True, **env) as (url, token, _, _):
            start = post("open")
            tab = start["assist"]["tab"]
            doc = start["model"]
            assert "error" in ask(doc, "private")
            assert "error" in ask(doc, "redirect")
            if new:
                assert not calls[:-2]
                candidate = ask(doc, "new")["model"]
                assert candidate["objects"]["Feed"]["source"] == "private.csv"
            else:
                for prompt in ("hidden", "overlap", "throttle", "duplicate"):
                    assert "error" in ask(doc, prompt)
                assert ask(doc, "ask")["kind"] == "question"
                candidate = ask(ask(doc, "dispatch")["model"], "revise")["model"]
                assert candidate["actions"]["SetDispatchPrice"]["rules"][-1] == "price <= 450000"
            args = dict(model=candidate, tab=tab)
            report = post("validate", **args)
            assert "review" in report, report
            assert "error" in post("export", **args)
            assert "error" in post("accept", tab=post("open")["assist"]["tab"], model=candidate,
                                   review=report["review"], acknowledge=True)
            assert post("accept", **args, review=report["review"], acknowledge=True)["accepted"]
            assert post("export", **args)["yaml"] == report["yaml"]
            assert "error" in post("export", tab=tab, model=doc)
            if not new:
                copy = project/"copy"
                shutil.copytree(ROOT/"examples/listings", copy, ignore=shutil.ignore_patterns(".onto"))
                (copy/"ontology.yaml").write_text(report["yaml"])
                for price, code in [(0, 1), (450000, 0), (450001, 1)]:
                    run = subprocess.run([binary, "act", "dispatch", "SetDispatchPrice", "1",
                                          json.dumps({"price": price}), "boundary"], cwd=copy,
                                         env={"PATH": os.environ["PATH"]}, capture_output=True)
                    assert run.returncode == code and (not code or b"rule failed" in run.stderr), run
                got = subprocess.check_output([binary, "get", "dispatch", "Listing", "1"], cwd=copy,
                                              env={"PATH": os.environ["PATH"]})
                assert json.loads(got)["agent"] == {"agent_id": 100, "name": "Ana Pop"}
            if not new and "--browser" in sys.argv:
                subprocess.run(["node", ROOT/"tests/assist.cjs", url], input=token, text=True, timeout=55, check=True)
            config.write_text("# changed")
            assert "error" in post("export", **args)
    config.write_bytes((ROOT/"deploy/ontology.yaml").read_bytes())
    with serve(binary, project, "--assist", author=True, **env) as (url, token, _, _):
        start = post("open")
        tab = start["assist"]["tab"]
        args = dict(model=start["model"], tab=tab)
        report = post("validate", **args)
        assert "review" in report and "86400" in report["yaml"], report
        assert ask(start["model"], "ask")["kind"] == "question"
        assert not any(s in str(calls[-1]) for s in ("alice", "tenant_id", "identity.example.com", "postgres://"))
    server.shutdown()
print("Assisted Author passed")
