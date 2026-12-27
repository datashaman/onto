"""One request per private systemd socket connection. Run in the Compose directory."""
from contextlib import closing
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode
from urllib.request import urlopen

import yaml
import users

POLICY = Path("project/ontology.yaml")
PRIVATE = Path("private")
CLIENT = os.getenv("EXPLORER_CLIENT", "explorer")


class Refused(Exception):
    pass


def authenticate(token, security, client=CLIENT):
    data = urlencode(dict(token=token, client_id=(PRIVATE / "client_id").read_text().strip(),
                          client_secret=(PRIVATE / "client_secret").read_text().strip())).encode()
    with urlopen(os.environ["ISSUER"] + "/protocol/openid-connect/token/introspect", data, timeout=10) as r:
        claims = json.load(r)
    aud = claims.get("aud")
    subject = claims.get("sub")
    if not (claims.get("active") is True and claims.get("iss") == security["issuer"]
            and claims.get("client_id") == client and security["resource"] in (aud if isinstance(aud, list) else [aud])
            and claims.get("exp", 0) > time.time() >= claims.get("nbf", 0)
            and "onto:use" in claims.get("scope", "").split()
            and isinstance(subject, str) and subject):
        raise Refused("Access denied")
    return subject


def authorize(token, security):
    subject = authenticate(token, security)
    if subject not in os.environ["ADMIN_SUBJECTS"].split():
        raise Refused("Access denied")
    return subject


def preview(project):
    result = {}
    for name, p in project["purposes"].items():
        fields = []
        for obj, definition in project["objects"].items():
            for field, prop in definition["properties"].items():
                if any(pattern in p["reads"] for pattern in ("*", obj + ".*", obj + "." + field)):
                    fields.append(obj + "." + field + (" (reason required)" if "identifier" in prop.get("tags", []) else ""))
        actions = project.get("actions", {})
        result[name] = dict(fields=fields, filters=p.get("filters", {}), quality=p.get("require_quality", []),
                            actions=[k for k, v in actions.items() if name in v["purposes"]],
                            reviews=[k for k, v in actions.items() if name == v.get("approval", {}).get("purpose")])
    return result


def replace_grants(raw, project):
    # Preserve the rest of the operator's file, including comments and source syntax.
    def child(node, key):
        return next(v for k, v in node.value if k.value == key)
    node = child(child(yaml.compose(raw, Loader=yaml.SafeLoader), "security"), "assignments")
    rows = project["security"]["assignments"]
    if node.flow_style or node.start_mark.line == 0 or not rows:
        raise Refused("Expected a nonempty block list of assignments")
    indent = " " * node.start_mark.column
    new = ("\n" + indent).join("- " + json.dumps(row, ensure_ascii=False) for row in rows)
    candidate = raw[:node.start_mark.index] + new + raw[node.value[-1].end_mark.index:]
    if yaml.safe_load(candidate) != project:
        raise Refused("Cannot safely update this YAML layout")
    return candidate


def install(content):
    with tempfile.NamedTemporaryFile(dir=POLICY.parent, mode="w", delete=False) as f:
        f.write(content)
        f.flush()
        os.fsync(f.fileno())
        os.fchmod(f.fileno(), POLICY.stat().st_mode & 0o777)
    os.replace(f.name, POLICY)


def activate():
    def counters():
        with urlopen("http://127.0.0.1:8080/metrics", timeout=3) as r:
            return dict(re.findall(r'onto_reload_total\{outcome="(\w+)"\} (\d+)', r.read().decode()))
    before = counters()
    subprocess.run(["docker", "compose", "kill", "-s", "HUP", "onto"], check=True,
                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=20)
    for _ in range(60):
        after = counters()
        if after["failure"] != before["failure"]:
            break
        if after["success"] != before["success"]:
            return
        time.sleep(.25)
    raise Refused("Policy reload failed")


def publish(raw, candidate):
    if POLICY.read_text() != raw:
        raise Refused("Policy changed. Refresh and review again.")
    install(candidate)
    try:
        subprocess.run(["docker", "compose", "exec", "-T", "-w", "/project", "onto", "sh", "/start.sh", "doctor"],
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, check=True, timeout=30)
    except Exception:
        install(raw)
        raise Refused("Policy validation failed. Previous file restored.")
    try:
        activate()
    except Exception:
        install(raw)
        activate()
        raise Refused("Activation failed. Previous policy restored.")


def manage(db, actor, request, raw, project, directory):
    op = request["operation"]
    revision = hashlib.sha256(raw.encode()).hexdigest()
    rows = project["security"]["assignments"]
    grants = [row for row in rows if row["client_id"] == CLIENT and "workspace" in row]
    managed = set(os.getenv("MANAGED_SUBJECTS", "").split())
    managed.update(row[0] for row in db.execute("select id from managed"))
    protected = set(os.environ["ADMIN_SUBJECTS"].split())
    managed -= protected
    accounts = {u["id"]: u for u in users.accounts(directory) if not u.get("serviceAccountClientId")}
    if op == "list":
        return dict(revision=revision, purposes=preview(project), tenants=sorted({r["tenant"] for r in rows}),
                    grants=grants, users=[dict(id=k, name=u["username"], enabled=u["enabled"], managed=k in managed)
                                         for k, u in accounts.items() if k in managed | protected],
                    audit=[dict(row) for row in db.execute("select * from events order by rowid desc limit 50")])
    if request.get("revision") != revision:
        raise Refused("Policy changed. Refresh and review again.")
    target = request["target"]
    if op == "create":
        if not re.fullmatch(r"[a-z0-9][a-z0-9_.@-]{0,63}", target) or target.startswith("service-account-"):
            raise Refused("Use a lowercase username of up to 64 characters")
        if any(u["username"].lower() == target for u in accounts.values()):
            raise Refused("Username already exists")
        name = target
    elif op in ("reset", "disable", "grant", "revoke") and target in managed and target in accounts:
        name = accounts[target]["username"]
        if not accounts[target]["enabled"] and op != "revoke":
            raise Refused("Account disabled")
    else:
        raise Refused("Protected or unknown account")
    detail = {}
    if op in ("grant", "revoke"):
        key = request["workspace"]
        old = next((r for r in grants if r["subject"] == target and r["workspace"] == key), None)
        if old:
            detail["before"] = old
            rows.remove(old)
        if op == "grant":
            tenant, purpose = request["tenant"], request["purpose"]
            if (not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", key) or purpose not in project["purposes"]
                    or tenant not in {r["tenant"] for r in rows + grants}
                    or any(r["tenant"] != tenant for r in grants if r["workspace"] == key)):
                raise Refused("Invalid workspace, tenant or purpose")
            new = dict(subject=target, client_id=CLIENT, workspace=key, purpose=purpose, tenant=tenant)
            rows.append(new)
            detail["after"] = new
        elif not old:
            raise Refused("Assignment no longer exists")
        candidate = replace_grants(raw, project)
    with db:
        event = db.execute("insert into events(actor,operation,username,detail,outcome) values(?,?,?,?,?)",
                           (actor, op, name, json.dumps(detail), "started")).lastrowid
    response = {}
    try:
        if op in ("grant", "revoke"):
            publish(raw, candidate)
        else:
            password = users.change(directory, op, target)
            if op == "create":
                password, subject = password
                db.execute("insert into managed values(?)", (subject,))
            if password:
                response["password"] = password
    except Exception:
        with db:
            db.execute("update events set outcome='failed' where rowid=?", (event,))
        raise
    with db:
        db.execute("update events set outcome='saved' where rowid=?", (event,))
    return response


def main():
    packet = json.loads(sys.stdin.buffer.readline(65537))
    with (PRIVATE / "admin.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        raw = POLICY.read_text()
        project = yaml.safe_load(raw)
        actor = authorize(packet["token"], project["security"])
        if project.get("reconciliation"):
            raise Refused("Reconciliation policies require offline review")
        with closing(sqlite3.connect(PRIVATE / "admin.sqlite")) as db:
            db.row_factory = sqlite3.Row
            db.execute("create table if not exists managed(id text primary key)")
            db.execute("""create table if not exists events(time text default current_timestamp,
                         actor text, operation text, username text, detail text, outcome text)""")
            return manage(db, actor, packet["request"], raw, project, users.directory())


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except Refused as error:
        print(json.dumps(dict(error=str(error))))
    except Exception as error:
        print(type(error).__name__, file=sys.stderr)
        print(json.dumps(dict(error="Administration failed. Check the audit history and service status.")))
