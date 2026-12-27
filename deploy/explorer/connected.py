"""Self-service live projects. Only approved destinations enter a worker."""
import hashlib
import json
from pathlib import Path
import re
import stat
from urllib.parse import quote
import uuid

import yaml

from admin import Refused
import sources
import public_db
import workspaces

TARGETS = Path("private/targets.json")
KEY = Path("private/connections.key")
FOLDERS = Path("inputs")


def targets(issuer, owner):
    return {name: item for name, item in sources.registry(TARGETS).items()
            if re.fullmatch(r"[A-Za-z0-9_-]{1,64}", name)
            and item["kind"] in ("postgres", "mysql", "files", "s3", "sheets") and item["issuer"] == issuer
            and any(workspaces.identity(issuer, sub) == owner for sub in item["subjects"])}


def cipher():
    from cryptography.fernet import Fernet
    mode = KEY.lstat().st_mode
    if not stat.S_ISREG(mode) or mode & 0o077:
        raise Refused("Connection key must be private.")
    return Fernet(KEY.read_bytes().strip())


def catalog(issuer, owner):
    result = {}
    for alias, entry in targets(issuer, owner).items():
        kind = entry["kind"]
        label = {"files":"Files", "s3":"S3", "sheets":"Google Sheets"}[kind] if kind in ("files","s3","sheets") else (
            f"{kind} · {entry['host']}:{entry.get('port',5432 if kind == 'postgres' else 3306)}"
            f"/{entry['database']} · {entry['schema']}")
        result[alias] = dict(kind=kind, label=label, pin=pin(entry))
    return result


def pin(entry):
    data = {k:v for k,v in entry.items() if k != "subjects"}
    return hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()


def destination(issuer, owner, alias):
    if alias.startswith(":"):
        entry = public_db.parse(alias)
        return entry, json.dumps([owner,alias,entry],sort_keys=True)
    entry = targets(issuer, owner).get(alias)
    if not entry:
        raise Refused("Destination unavailable.")
    # A renamed or repointed endpoint must never receive previously saved credentials.
    target = {k:v for k,v in entry.items() if k != "subjects"}
    return target, json.dumps([owner, alias, target], sort_keys=True)


def settings(entry, alias, auth):
    kind = entry["kind"]
    if kind == "files":
        folder = FOLDERS / alias
        if folder.is_symlink() or not folder.is_dir():
            raise Refused("Directory unavailable.")
        return {}, ["/inputs"], dict(inputs=folder)
    user, password = auth
    if not all(isinstance(v, str) and 0 < len(v) <= 1024 and "\0" not in v for v in auth):
        raise Refused("Enter a database user and password.")
    host, db, schema = entry["host"], entry["database"], entry["schema"]
    if not re.fullmatch(r"[a-zA-Z0-9.-]+", host) or not all(
            re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]{0,63}", s) for s in (db, schema)):
        raise Refused("Check the configured database and schema.")
    port = int(entry.get("port", 5432 if kind == "postgres" else 3306))
    options = dict(network=True)
    client_port = port
    if alias.startswith(":"):
        options = dict(public=(host,public_db.resolve(host,port)))
        client_port = 15432
    url = f"{kind}://{quote(user,safe='')}:{quote(password,safe='')}@{host}:{client_port}/{db}"
    if kind == "postgres":
        url += "?sslmode=verify-full"
    return {"SOURCE_DATABASE_URL":url}, [kind+"://source", "--schema", schema], options


def execute(run, entry, alias, auth, payload):
    if entry["kind"] in ("s3", "sheets"):
        try:
            return run(dict(payload, sourceEntry=entry), network=True)
        except Exception:
            raise Refused("Cannot open the configured cloud source. Check access and fields.") from None
    env, args, options = settings(entry, alias, auth)
    try:
        return run(dict(payload, liveSource=args, env=env), **options)
    except Exception:
        raise Refused("Connection failed. Check access, TLS, supported fields and unique keys.") from None


def handle(db, req, issuer, owner, run):
    op = req["operation"]
    alias = req["target"]
    entry, binding = destination(issuer, owner, alias)
    if not alias.startswith(":") and pin(entry) != req.get("pin"):
        raise Refused("Destination changed. Reload Explorer.")
    auth = [] if entry["kind"] in ("files", "s3", "sheets") else [req["username"], req["password"]]
    if op == "rotate" and not auth:
        raise Refused("Only database passwords can be updated.")
    if op == "rotate":
        key = req["id"]
        row = db.execute("select token,ontology from live join projects on id=project where id=? and target=?",
                         (key,alias)).fetchone()
        if not row or not row[0]:
            raise Refused("Connection unavailable.")
        vault = cipher()
        saved, project, previous = json.loads(vault.decrypt(row[0]))
        if saved != binding or project != key or previous[0] != auth[0]:
            raise Refused("Keep the same destination and user or register a new project.")
        execute(run, entry, alias, auth, {})
        token = vault.encrypt(json.dumps([binding,key,auth]).encode())
        with db:
            if not db.execute("update live set token=? where project=? and token=?", (token,key,row[0])).rowcount:
                raise Refused("Connection changed. Reopen the project.")
        return {}
    raw = execute(run, entry, alias, auth, {})["ontology"]
    if entry["kind"] in ("sheets", "s3"):
        model = yaml.safe_load(raw)
        obj = model["objects"][entry["object"]]
        obj["properties"] = {f:obj["properties"][f] for f in entry["fields"]}
        if obj["key"] not in obj["properties"]:
            raise Refused("Include the key in the configured cloud fields.")
        for field in entry.get("identifiers", []):
            obj["properties"][field]["tags"] = ["identifier"]
        model["objects"] = {entry["object"]:obj}
        raw = json.dumps(model)
    schema = workspaces.schema(raw)
    revision = hashlib.sha256((binding+raw).encode()).hexdigest()
    if op == "inspect":
        return dict(objects=schema, revision=revision)
    if revision != req["revision"]:
        raise Refused("Source changed. Discover datasets again.")
    objects = yaml.safe_load(raw)["objects"]
    names = req["datasets"]
    if not isinstance(names, list) or not 1 <= len(names) <= 30 or not set(names) <= objects.keys():
        raise Refused("Choose one to thirty discovered datasets.")
    selected = {n:objects[n] for n in names}
    for obj in selected.values():
        obj["links"] = {k:v for k,v in obj.get("links", {}).items() if v["to"] in selected}
    policy = json.dumps(dict(objects=selected,purposes={"local":dict(reads=["*"])},actions={}))
    if op == "preview":
        name = names[0]
        fields = [f for f in schema[name]["fields"] if f not in schema[name]["identifiers"]]
        if not fields:
            raise Refused("All fields require justification. Open the registered project to provide a reason.")
        def quoted(s):
            return '"' + s.replace('"','""') + '"'
        sql = f'SELECT {", ".join(map(quoted,fields))} FROM {quoted(name.lower())} LIMIT 5'
        reply = execute(run, entry, alias, auth, dict(ontology=policy,tool="query",args=dict(sql=sql,format="json")))
        return dict(rows=json.loads(reply["result"]["content"][0]["text"]))
    key = uuid.uuid4().hex
    name = req["name"].strip()
    if not name.isprintable() or not 1 <= len(name) <= 64:
        raise Refused("Choose a project name of up to 64 characters.")
    execute(run, entry, alias, auth, dict(ontology=policy,tool="describe",args={}))
    token = cipher().encrypt(json.dumps([binding,key,auth]).encode()) if entry["kind"] != "files" else b""
    with db:
        db.execute("begin immediate")
        if db.execute("select (select count(*) from projects)+(select count(*) from native)").fetchone()[0] >= 10:
            raise Refused("Limit of ten projects.")
        if db.execute("select 1 from projects where name=? union select 1 from native where name=?", (name,name)).fetchone():
            raise Refused("Choose a different project name.")
        db.execute("insert into projects values(?,?,?,?)", (key,name,"{}",policy))
        db.execute("insert into live values(?,?,?)", (key,alias,token))
    return dict(id=key)


def runner(db, key, issuer, owner, run):
    if not db.execute("select 1 from sqlite_master where name='live'").fetchone():
        return run
    row = db.execute("select target,token from live where project=?", (key,)).fetchone()
    if not row:
        return run
    alias, token = row
    entry, binding = destination(issuer, owner, alias)
    auth = []
    if not token and entry["kind"] != "files":
        raise Refused("Destination changed. Reconnect the project.")
    if token:
        saved, project, auth = json.loads(cipher().decrypt(token))
        if saved != binding or project != key:
            raise Refused("Destination changed. Reconnect the project.")
    return lambda payload: execute(run, entry, alias, auth, payload)


WRITERS = Path("private/writers.json")


def writers(issuer, owner):
    return {name:entry for name,entry in sources.registry(WRITERS).items()
            if re.fullmatch(r"[A-Za-z0-9_-]{1,64}", name) and entry["issuer"] == issuer
            and any(workspaces.identity(issuer, sub) == owner for sub in entry["subjects"])
            and re.fullmatch(r"(?:s3://[a-z0-9.-]+/[\w./-]+\.parquet|(?:postgres|mysql)://[\w]+/[\w]+/[\w]+)",entry["target"])}
