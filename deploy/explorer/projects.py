"""Authenticated private projects. Only the disposable worker parses user files."""
import base64
from contextlib import closing
import workspaces
import sources
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import uuid

import yaml
from admin import POLICY, Refused, authenticate

ROOT = Path("projects")
LIMIT = 8 * 1024 * 1024
MAX_PACKET = 12 * 1024 * 1024


def worker(payload, *, connector=False):
    # Only host-approved imports have network access. Never forward a browser payload to that worker.
    cmd = ["docker", "run", "--rm", "-i", "--network=bridge" if connector else "--network=none", "--read-only", "--cap-drop=ALL",
           "--security-opt=no-new-privileges", "--pids-limit=64", "--memory=768m", "--cpus=1",
           "--log-driver=none", "--tmpfs=/tmp:rw,noexec,nosuid,size=96m", "onto-project:1.32.0"]
    if connector:
        cmd[4:4] = ["--entrypoint", "timeout"]
        cmd.extend(["-k", "2", "35", "python3", "-B", "/source_worker.py"])
    with tempfile.TemporaryFile() as out:
        result = subprocess.run(cmd, input=json.dumps(payload).encode(), stdout=out,
                                stderr=subprocess.DEVNULL, timeout=60)
        if result.returncode or out.tell() > (MAX_PACKET if connector else 2 * 1024 * 1024):
            raise Refused("Could not process this request. Check file formats or request fewer rows.")
        out.seek(0)
        reply = json.load(out)
    if "error" in reply:
        raise Refused(reply["error"])
    return reply


def upload(req):
    files, keys = req["files"], req.get("keys", [])
    if not isinstance(files, dict) or not 1 <= len(files) <= 10:
        raise Refused("Choose one to ten files.")
    if not isinstance(keys, list) or any(not re.fullmatch(r"[A-Za-z0-9_]+=[A-Za-z0-9_]+", k) for k in keys):
        raise Refused("Use Object=column for each key.")
    total = 0
    names = set()
    for name, content in files.items():
        if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}\.(csv|json|parquet|xlsx)", name):
            raise Refused("Use a simple file name such as Orders.csv.")
        if name.endswith(".xlsx") and len(files) != 1:
            raise Refused("Import one Excel workbook separately.")
        names.add(name.split(".")[0].lower())
        total += len(base64.b64decode(content, validate=True))
    if total > LIMIT or not total or len(names) != len(files):
        raise Refused("Use distinct object names and at most 8 MiB in total.")
    return files, keys


def handle(db, req, issuer, owner):
    op = req["operation"]
    if op in ("edit", "publish", "unpublish"):
        return workspaces.edit(db, issuer, req, worker)
    if op == "list":
        catalog = sources.available(issuer, owner)
        items = [dict(id=k, name=n, **(dict(connection=alias, refreshed=at) if alias else {}))
                 for k,n,alias,at in db.execute("select id,name,alias,refreshed from projects left join connections on project=id order by name")]
        return dict(connections={k:v["kind"] for k,v in catalog.items()},
                    projects=items + workspaces.shared(ROOT, owner, req, worker))
    if op == "create":
        name = req["name"].strip()
        if not name.isprintable() or not 1 <= len(name) <= 64:
            raise Refused("Choose a project name of up to 64 characters.")
        alias = req.get("connection")
        files, keys = upload(sources.fetch(issuer, owner, alias, worker) if alias else req)
        with db:
            db.execute("begin immediate")
            if db.execute("select count(*) from projects").fetchone()[0] >= 10:
                raise Refused("Delete a project before adding another. Limit 10.")
            if db.execute("select 1 from projects where name=?", (name,)).fetchone():
                raise Refused("Choose a different project name.")
            result = worker(dict(files=files, keys=keys))
            key = uuid.uuid4().hex
            db.execute("insert into projects values(?,?,?,?)", (key, name, json.dumps(files), result["ontology"]))
            if alias:
                db.execute("insert into connections(project,alias) values(?,?)", (key, alias))
        return dict(id=key, summary=result["summary"])
    key = req["id"]
    if op == "refresh":
        row = db.execute("select alias,ontology from projects join connections on project=id where id=?", (key,)).fetchone()
        if not row:
            raise Refused("Connected project unavailable")
        files, keys = upload(sources.fetch(issuer, owner, row[0], worker))
        candidate = worker(dict(files=files, keys=keys))
        if candidate["ontology"] != row[1]:
            raise Refused("Schema changed. Import a new project and review its permissions.")
        with db:
            if db.execute("update projects set files=? where id=? and ontology=?",
                          (json.dumps(files),key,row[1])).rowcount != 1:
                raise Refused("Project changed")
            db.execute("update connections set refreshed=current_timestamp where project=?", (key,))
        return {}
    if op == "delete":
        with db:
            db.execute("delete from connections where project=?", (key,))
            db.execute("delete from spaces where project=?", (key,))
            if db.execute("delete from projects where id=?", (key,)).rowcount != 1:
                raise Refused("Project unavailable")
        return {}
    if op != "read" or req["tool"] not in ("describe", "query", "get") or len(json.dumps(req["args"])) > 65536:
        raise Refused("Read-only project")
    if key.startswith("shared-"):
        return workspaces.shared(ROOT, owner, req, worker)
    row = db.execute("select files,ontology from projects where id=?", (key,)).fetchone()
    if not row:
        raise Refused("Project unavailable")
    return worker(dict(files=json.loads(row[0]), ontology=row[1], tool=req["tool"], args=req["args"]))


def projects(issuer, subject, req):
    owner = workspaces.identity(issuer, subject)
    with closing(sqlite3.connect(ROOT / (owner + ".sqlite"), timeout=10)) as db:
        db.execute("pragma secure_delete=on")
        db.execute("create table if not exists projects(id text primary key,name text unique,files text,ontology text)")
        db.execute("create table if not exists activity(time text default current_timestamp, project text, operation text)")
        db.execute("create table if not exists connections(project text primary key,alias text,refreshed text default current_timestamp)")
        workspaces.setup(db)
        result = handle(db, req, issuer, owner)
        op = req["operation"]
        if op != "list":
            with db:
                db.execute("insert into activity(project,operation) values(?,?)",
                           (result["id"] if op == "create" else req["id"], req["tool"] if op == "read" else op))
                db.execute("delete from activity where rowid <= (select max(rowid) - 10000 from activity)")
        return result


def main():
    raw = sys.stdin.buffer.readline(MAX_PACKET + 1)
    if len(raw) > MAX_PACKET:
        raise Refused("Upload too large")
    packet = json.loads(raw)
    security = yaml.safe_load(POLICY.read_text())["security"]
    subject = authenticate(packet["token"], security)
    return projects(security["issuer"], subject, packet["request"])


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except Refused as error:
        print(json.dumps(dict(error=str(error))))
    except Exception as error:
        print(type(error).__name__, file=sys.stderr)
        print(json.dumps(dict(error="Project request failed. Check your input or try again.")))
