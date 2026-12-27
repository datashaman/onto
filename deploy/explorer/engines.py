"""Only operator-installed native projects may use mounts and source credentials."""
import base64
import hashlib
import io
import tempfile
import zipfile
import json
import uuid
from pathlib import Path
import re

from admin import Refused
import sources
import operations
import time
import workspaces

REGISTRY = Path("private/engines.json")
ROOT = Path("engines")
PACKAGES = Path("projects/packages")


def package(entry, key):
    digest = entry["package_sha256"]
    if not isinstance(digest, str) or not re.fullmatch("[a-f0-9]{64}", digest):
        raise Refused("Invalid native package pin.")
    return PACKAGES / key / digest


def install(entry, key, encoded):
    dest = package(entry, key)
    raw = base64.b64decode(encoded, validate=True)
    if len(raw) > 8*1024*1024 or hashlib.sha256(raw).hexdigest() != dest.name:
        raise Refused("Choose the exact ZIP approved by the operator (up to 8 MiB).")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        raise Refused("This version is already installed.")
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp, zipfile.ZipFile(io.BytesIO(raw)) as archive:
        root = Path(temp)
        files = archive.infolist()
        if len(files)>256 or sum(f.file_size for f in files)>32*1024*1024:
            raise Refused("Use up to 256 entries and 32 MiB expanded.")
        for item in files:
            parts = item.filename.removesuffix("/").split("/")
            if (parts[0] == "output" or len(parts)>12 or
                    not all(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_. -]{0,127}", part) for part in parts)):
                raise Refused("Use simple relative paths without private state or output.")
            if item.is_dir():
                continue
            path = root.joinpath(*parts)
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as out:
                out.write(archive.read(item))
            path.chmod(0o644)
        if not (root/"ontology.yaml").is_file():
            raise Refused("Include ontology.yaml at the ZIP root.")
        for name in (".onto","output"):
            (root/name).mkdir()
        for folder in [root, *root.rglob("*")]:
            if folder.is_dir():
                folder.chmod(0o755)
        root.rename(dest)
    return {}



CONTROLS = {
    "compare": "compare", "discover": "discover", "quality": "monitor", "drift": "monitor",
    "saveSchema": "baseline", "promote": "baseline", "tenantReport": "inspect",
    "scanMatches": "match", "previewMatch": "match", "confirmMatch": "match", "cancelMatch": "match",
}


def field(req, key):
    value = req.get(key)
    if not isinstance(value, str) or not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}", value):
        raise Refused("Enter a valid " + key + ".")
    return value


def control(db, req, grant, entry, payload):
    op = req["operation"]
    if grant.get(CONTROLS[op]) is not True:
        raise Refused("Operator grant required.")
    args = []
    if op == "compare":
        args = [field(req, "left"), field(req, "right")]
    elif op == "tenantReport":
        args = [field(entry, "dataset"), field(grant, "tenant")]
        payload["env"] = entry.get("inspect_env", {})
    elif op in ("saveSchema", "drift"):
        args = [".onto/schema-" + field(req, "baseline") + ".json"]
    elif op == "promote":
        args = [field(req, "object"), "--observation", field(req, "observation")]
    elif op.endswith("Match") or op == "scanMatches":
        args = [field(req, "view")]
    payload.update(control=op, params=args)
    if op not in ("previewMatch", "confirmMatch", "cancelMatch"):
        return
    body = req.get("decision")
    encoded = json.dumps([payload["purpose"], args, body], sort_keys=True).encode()
    if not isinstance(body, dict) or len(encoded) > 60000:
        raise Refused("Invalid decision.")
    digest = hashlib.sha256(encoded).hexdigest()
    payload["decision"] = body
    db.execute("""create table if not exists match_previews(
                  project text primary key, token text, digest text, expires integer)""")
    if op in ("confirmMatch","cancelMatch"):
        with db:
            if not db.execute("""delete from match_previews where project=? and token=?
                              and digest=? and expires>unixepoch()""",
                              (req["id"], field(req, "token"), digest)).rowcount:
                raise Refused("Preview this decision again.")
        payload["decision"] = dict(body, acknowledge=req.get("acknowledge") is True)
    else:
        return digest


def available(issuer, owner):
    result = {}
    for alias, entry in sources.registry(REGISTRY).items():
        if not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", alias) or entry["issuer"] != issuer:
            continue
        for subject, grant in entry["grants"].items():
            if workspaces.identity(issuer, subject) == owner:
                result["engine-"+alias] = (entry, grant)
    return result


def listing(db, issuer, owner):
    items = []
    for key, (entry, grant) in available(issuer, owner).items():
        item = dict(id=key, name=key[7:], engine=True, purpose=grant["purpose"],
                    history=grant.get("history") is True, correct=grant.get("correct") is True, operate=grant.get("operate") is True)
        for permission in ("diagnose", "audit", "recover", *CONTROLS.values()):
            item[permission] = grant.get(permission) is True
        if "package_sha256" in entry:
            item["installed"] = package(entry, key).is_dir()
            item["install"] = grant.get("install") is True
        schedule = db.execute("select hours,due,status from schedules where project=?", (key,)).fetchone()
        if schedule and item["operate"]:
            item.update(hours=schedule[0], due=schedule[1], status=schedule[2])
        items.append(item)
    return items


def handle(db, req, issuer, owner, worker, trigger):
    key = req["id"]
    access = available(issuer, owner).get(key)
    if not access:
        raise Refused("Live project unavailable.")
    entry, grant = access
    folder = ROOT / key[7:]
    if folder.is_symlink() or not folder.is_dir():
        raise Refused("Live project unavailable.")
    op = req["operation"]
    payload = dict(engine=True, env=entry.get("env", {}), user=owner, purpose=grant["purpose"])
    if "package_sha256" in entry:
        if op == "installPackage" and grant.get("install") is True:
            return install(entry, key, req["archive"])
        source = package(entry, key)
        if not source.is_dir():
            raise Refused("Install the approved native project first.")
        payload["packageRoot"] = str(source.absolute())
    if op in CONTROLS:
        digest = control(db, req, grant, entry, payload)
        if op == "cancelMatch":
            return {}
    elif op in ("read", "correct"):
        tool, args = req["tool"], req["args"]
        if op == "correct":
            if grant.get("correct") is not True or not re.fullmatch(r"act_[A-Za-z0-9_]+", tool):
                raise Refused("Correction unavailable.")
        elif tool not in ("describe", "query", "get", "reconcile_provenance"):
            raise Refused("Operation unavailable.")
        if not isinstance(args, dict) or len(json.dumps(args)) > 65536 or "run_id" in args:
            raise Refused("Invalid arguments.")
        payload.update(tool=tool, args=args)
    elif op in ("history", "conflicts", "identityHistory") and grant.get("history") is True:
        obj, record = req["object"], req["key"]
        if (not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*",obj) or not isinstance(record,str)
                or not record.isprintable() or not 1 <= len(record) <= 512 or record.startswith("-")):
            raise Refused("Choose a record with a simple key.")
        payload["record"] = [op, obj, record]
    elif op in ("doctor","audit","verifyProjection","rebuildProjection"):
        permission = {"doctor":"diagnose","audit":"audit","verifyProjection":"recover","rebuildProjection":"recover"}[op]
        if grant.get(permission) is not True:
            raise Refused("Operator grant required.")
        if op == "rebuildProjection" and req.get("confirm") != key:
            raise Refused("Confirm the project before rebuilding.")
        payload["maintenance"] = op
    elif grant.get("operate") is True and op in ("plan", "test", "refresh", "schedule"):
        if op == "schedule":
            with db:
                schedule(db, key, req["hours"])
            return {}
        payload["job"] = op
        if op in ("plan", "refresh"):
            payload["env"] = {**payload["env"], **entry.get("build_env", {})}
    else:
        raise Refused("Operation unavailable.")
    started = time.monotonic()
    status = "Build failed"
    try:
        result = worker(payload, engine=folder, network=entry.get("network") is True)
        if op == "previewMatch":
            result["token"] = uuid.uuid4().hex
            with db:
                db.execute("insert or replace into match_previews values(?,?,?,unixepoch()+120)",
                           (key, result["token"], digest))
        status = "Succeeded"
        return result
    finally:
        if op == "refresh":
            with db:
                operations.record(db,key,trigger,status,started)


def schedule(db, key, hours):
    if type(hours) is not int or hours not in (0, 1, 24):
        raise Refused("Choose manual, hourly or daily.")
    db.execute("update monitors set retry_at=null where project=?", (key,))
    db.execute("delete from schedules where project=?", (key,))
    if hours:
        db.execute("insert into schedules values(?,?,datetime('now',?), 'Waiting')",
                   (key, hours, f"+{hours} hours"))
