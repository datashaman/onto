"""Run one snapshot or operator-managed engine request in a disposable container."""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

INIT = dict(protocolVersion="2025-11-25", capabilities={}, clientInfo=dict(name="projects", version="1"))


def rpc(tool, args, purpose="local"):
    with subprocess.Popen(["onto", "mcp", purpose], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        def send(method, params, seq=None):
            msg = dict(jsonrpc="2.0", method=method, params=params)
            if seq:
                msg["id"] = seq
            proc.stdin.write(json.dumps(msg).encode() + b"\n")
            proc.stdin.flush()
            if seq:
                return json.loads(proc.stdout.readline(1500000))["result"]
        try:
            send("initialize", INIT, 1)
            send("notifications/initialized", {})
            return send("tools/call", dict(name=tool, arguments=args), 2)
        finally:
            proc.kill()


def live(req):
    os.environ.update(req["env"])
    os.environ.update(USER=req["user"], ONTO_BOUNDED_MCP="1")
    if "control" in req:
        op, args = req["control"], req["params"]
        commands = {
            "compare": ["compare", *args], "discover": ["discover", "--links", req["purpose"]],
            "quality": ["status", "--refresh"], "promote": ["status", "--promote", *args],
            "drift": ["drift", "--from", *args], "saveSchema": ["drift", "--baseline", *args],
            "tenantReport": ["inspect", *args, "--output", "/tmp/inspection.html"],
            "scanMatches": ["reconcile", req["purpose"], *args, "--json"],
            "previewMatch": ["reconcile", req["purpose"], *args, "--preview-json"],
            "confirmMatch": ["reconcile", req["purpose"], *args, "--confirm-json"],
        }
        with tempfile.TemporaryDirectory() as tmp:
            command = commands[op]
            if op == "tenantReport":
                command[-1] = str(Path(tmp) / "inspection.html")
            result = subprocess.run(["onto", *command], input=json.dumps(req.get("decision")),
                                    stdout=subprocess.PIPE, text=True)
            if result.returncode:
                return dict(error="Command failed. Check access, inputs and current source state.")
            if op == "tenantReport":
                return dict(name="inspection.html", data=base64.b64encode(Path(command[-1]).read_bytes()).decode())
            if op in ("scanMatches", "previewMatch", "confirmMatch"):
                review = json.loads(result.stdout)
                if op == "previewMatch":
                    # Confirmation replays the revision-bound action and assigns final IDs.
                    review.pop("decision")
                    if review["after"] and not review["before"]:
                        review["after"].pop("id", None)
                return dict(review=json.dumps(review))
            return dict(report=result.stdout[:32000], truncated=len(result.stdout)>32000)
    if "maintenance" in req:
        commands = {"doctor":["doctor","--connect"], "audit":["audit"],
                    "verifyProjection":["projection","check"], "rebuildProjection":["projection","rebuild"]}
        op = req["maintenance"]
        result = subprocess.run(["onto", *commands[op]], stdout=subprocess.PIPE, text=True)
        if result.returncode:
            return dict(error="Projection unavailable or inconsistent. Check the store and backups on the host."
                        if op.endswith("Projection") else "Command failed. Check configuration and access on the host.")
        return dict(report=result.stdout[:32000], truncated=len(result.stdout)>32000)
    if "record" in req:
        op, obj, key = req["record"]
        commands = {"history":["history",obj,key], "conflicts":["conflicts",req["purpose"],obj,key],
                    "identityHistory":["reconcile",req["purpose"],obj,"--history",key]}
        result = subprocess.run(["onto", *commands[op]], stdout=subprocess.PIPE, text=True)
        if result.returncode:
            return dict(error="Record review unavailable. Check permissions and version tracking.")
        return dict(report=result.stdout[:32000], truncated=len(result.stdout)>32000)
    if "job" in req:
        jobs = {"plan": [["build", "--plan"]], "refresh": [["build", "--all", "--verify"]],
                "test": [["test", "transforms"]]}
        commands = jobs[req["job"]]
        if req["job"] in ("test", "refresh") and Path("onto.tests.yaml").is_file():
            commands.insert(0, ["test"])
        if req["job"] == "test" and Path("onto.metrics.yaml").is_file():
            commands.append(["test", "metrics"])
        output = []
        for command in commands:
            result = subprocess.run(["onto", *command], stdout=subprocess.PIPE, text=True)
            if result.returncode:
                return dict(error="Failed: onto " + " ".join(command) + ". Check the project and destination before retrying.")
            output.append(result.stdout.strip() or "Passed: onto " + " ".join(command))
        return dict(report="\n".join(output)[:16000])
    result = rpc(req["tool"], req["args"], req["purpose"])
    if result.get("isError"):
        return dict(error="Request refused. Check the project, permissions, fields and result size.")
    return dict(result=result)


def native_project(req):
    import io
    import re
    import zipfile

    raw = base64.b64decode(req["native"], validate=True)
    if len(raw)>8*1024*1024:
        return dict(error="Use a ZIP up to 8 MiB.")
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        files = archive.infolist()
        if len(files)>256 or sum(f.file_size for f in files)>32*1024*1024:
            return dict(error="Use up to 256 entries and 32 MiB expanded.")
        for item in files:
            parts = item.filename.removesuffix("/").split("/")
            if (parts[0] in ("output","connections") or len(parts)>12 or
                    not all(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_. -]{0,127}", part) for part in parts)):
                return dict(error="Use relative paths without hidden files, connections or output.")
            if not item.is_dir():
                path = Path(*parts)
                path.parent.mkdir(parents=True, exist_ok=True)
                with path.open("xb") as out:
                    out.write(archive.read(item))
    if not Path("ontology.yaml").is_file():
        return dict(error="Include ontology.yaml at the ZIP root.")
    for alias, files in req["sources"].items():
        folder = Path("connections") / alias
        folder.mkdir(parents=True)
        for name, content in files.items():
            if not re.fullmatch(r"[A-Za-z0-9_]+\.json",name):
                return dict(error="Invalid connection file.")
            (folder/name).write_bytes(base64.b64decode(content,validate=True))
    output = Path("output")
    output.mkdir()
    result = live(dict(req,env={},user="owner"))
    if req.get("job") == "refresh" and "error" not in result:
        paths = [p for p in output.rglob("*") if p.is_file() and not p.is_symlink()]
        if not paths or len(paths)>256 or sum(p.stat().st_size for p in paths)>32*1024*1024:
            return dict(error="Write 1–256 files totaling up to 32 MiB under output/.")
        data = io.BytesIO()
        with zipfile.ZipFile(data,"w") as archive:
            for path in paths:
                archive.write(path)
        result["output"] = base64.b64encode(data.getvalue()).decode()
    return result


def run(req):
    if "native" in req:
        return native_project(req)
    if "sourceEntry" in req:
        from source_worker import prepare
        env = {}
        req["liveSource"] = prepare(req["sourceEntry"], env)
        req["env"] = env
    if "liveSource" in req:
        os.environ.update(req["env"], ONTO_BOUNDED_MCP="1")
        if "ontology" not in req and "checks" not in req:
            if req["liveSource"]:
                subprocess.run(["onto","init",*req["liveSource"]],stdout=subprocess.DEVNULL,check=True)
            return dict(ontology=Path("ontology.yaml").read_text())
    Path("data").mkdir()
    source = "./data"
    for name, content in req.get("files", {}).items():
        raw = base64.b64decode(content, validate=True)
        if name.endswith(".json") and raw.lstrip().startswith(b"["):
            raw = b"\n".join(json.dumps(row, ensure_ascii=False).encode() for row in json.loads(raw))
        if name.endswith(".xlsx"):
            source = "./data/" + name
        (Path("data") / name).write_bytes(raw)
    config = Path("ontology.yaml")
    if "checks" in req:
        for policy, purpose, sql, label in req["checks"]:
            config.write_text(policy)
            Path("onto.metrics.yaml").write_text(json.dumps({"reference":dict(purpose=purpose, reconcile=sql)}))
            check = subprocess.run(["onto", "test", "metrics"], stdout=subprocess.DEVNULL)
            if check.returncode:
                return dict(error="Quality check failed. Check the selected fields and rules." if label == "Quality"
                            else "Reconciliation failed. Check the query, permissions and exact totals.")
        return dict(verified=True)
    if "ontology" in req:
        config.write_text(req["ontology"])
        if "archive" in req:
            import zipfile
            with zipfile.ZipFile("project.zip", "w") as archive:
                archive.write(config)
                for name in req["files"]:
                    archive.write(Path("data") / name)
            return dict(name="project.zip", data=base64.b64encode(Path("project.zip").read_bytes()).decode())
        if "writer" in req:
            subprocess.run(["onto","build","--all","--verify"], env={**os.environ, **req["writer"]},
                           stdout=subprocess.DEVNULL, check=True)
            return dict(published=True)
        if "artifact" in req:
            folder = Path("output")
            folder.mkdir()
            result = subprocess.run(["onto","build","--all","--verify"],stdout=subprocess.DEVNULL)
            files = list(folder.glob("*.parquet" if req["artifact"] == "parquet" else "*.db"))
            if result.returncode or len(files) != 1 or files[0].stat().st_size > 32*1024*1024:
                return dict(error="Build failed. Check unique keys, output fields and the 32 MiB file limit.")
            return dict(name=files[0].name, data=base64.b64encode(files[0].read_bytes()).decode())
        if "sql" in req:
            from source_worker import materialize
            try:
                return dict(files=materialize(req["object"], req["sql"]))
            except (ValueError, subprocess.CalledProcessError):
                return dict(error="Check the read-only SQL and return between one row and 8 MiB.")
        result = rpc(req["tool"], req["args"], req.get("purpose", "local"))
        if "liveSource" in req and result.get("isError"):
            return dict(error="Live query failed.")
        return dict(result=result)
    init = subprocess.run(["onto", "init", source, *req["keys"]], capture_output=True, text=True)
    report = init.stdout + init.stderr
    if init.returncode or (source == "./data" and "Skipped " in init.stderr):
        return dict(error="Discovery failed. Check headers and unique keys.\n" + report[:1800])
    # Only an owner can call these three read tools. Keep identifier tags and require reasons.
    policy = config.read_text()
    suffix = "purposes:\n  local:\n    reads: []\nactions: {}\n"
    if not policy.endswith(suffix):
        return dict(error="Unexpected generated policy")
    policy = policy[:-len(suffix)] + suffix.replace("[]", '["*"]')
    config.write_text(policy)
    if rpc("describe", {}).get("isError"):
        return dict(error="Cannot open generated project")
    return dict(ontology=policy, summary=report.split("Created ontology.yaml")[0][:2000])


if __name__ == "__main__":
    packet = json.load(sys.stdin)
    if packet.get("engine"):
        os.chdir("/engine")
        print(json.dumps(live(packet)))
    else:
        with tempfile.TemporaryDirectory() as folder:
            os.chdir(folder)
            if packet.get("relay"):
                import relay
                with relay.listen(("127.0.0.1",15432), "/db.sock"):
                    print(json.dumps(run(packet)))
            else:
                print(json.dumps(run(packet)))
