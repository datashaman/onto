"""Compile a restricted model editor into an Onto policy. Never accept source paths or SQL."""
from contextlib import closing
import hashlib
import json
import re
import sqlite3
from urllib.parse import urlencode
import uuid

import yaml
import users
from admin import Refused


def identity(issuer, subject):
    return hashlib.sha256(json.dumps([issuer, subject]).encode()).hexdigest()


def members(issuer, names, previous):
    if not isinstance(names, list) or not 1 <= len(names) <= 30:
        raise Refused("Enter one to thirty existing usernames.")
    directory = users.directory()
    result = {}
    for name in names:
        if not re.fullmatch(r"[a-zA-Z0-9_.@-]{1,100}", name):
            raise Refused("Invalid username.")
        found = directory("?" + urlencode(dict(username=name, exact="true")))
        if len(found) != 1 or not found[0]["enabled"] or found[0].get("serviceAccountClientId"):
            raise Refused("Choose an existing active user.")
        result[name] = identity(issuer, found[0]["id"])
        if name in previous and previous[name] != result[name]:
            raise Refused("Account changed. Remove this member before inviting the replacement.")
    return result


def schema(raw):
    model = yaml.safe_load(raw)
    return {name: dict(key=obj["key"], fields=list(obj["properties"]),
                       identifiers=[k for k,v in obj["properties"].items() if "identifier" in v.get("tags", [])])
            for name, obj in model["objects"].items()}


def compile_policy(raw, spec):
    objects = yaml.safe_load(raw)["objects"]
    fields = {f"{name}.{field}" for name, obj in objects.items() for field in obj["properties"]}
    reads = set(spec["reads"])
    tags = set(spec.get("identifiers", []))
    if not reads or not (reads | tags) <= fields:
        raise Refused("Select known fields to publish.")
    purpose = spec["purpose"]
    if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]{0,63}", purpose):
        raise Refused("Use a simple purpose name.")
    column, value = spec.get("column", ""), spec.get("value", "")
    if (column or value) and not (re.fullmatch(r"[A-Za-z0-9_]+", column) and re.fullmatch(r"[A-Za-z0-9_-]{1,128}", value)):
        raise Refused("Choose a tenant field and a simple text value.")
    visible = {}
    for name, obj in objects.items():
        chosen = {k: v for k,v in obj["properties"].items() if f"{name}.{k}" in reads}
        if not chosen:
            continue
        if obj["key"] not in chosen:
            raise Refused(f"Include the key {name}.{obj['key']} or remove all its fields.")
        if column and column not in obj["properties"]:
            raise Refused(f"Tenant field missing from {name}.")
        for k in chosen:
            if f"{name}.{k}" in tags:
                chosen[k]["tags"] = ["identifier"]
        visible[name] = dict(key=obj["key"], properties=chosen, links={})
    for path, metric in spec.get("metrics", {}).items():
        if path not in reads or not isinstance(metric, dict):
            raise Refused("Select each metric field for reading.")
        name, field = path.split(".", 1)
        props = visible[name]["properties"]
        grain = metric.get("grain")
        if not isinstance(grain, list) or any(
                not isinstance(k, str) or k not in props or "identifier" in props[k].get("tags", [])
                for k in [field, *grain]):
            raise Refused("Metric and grain fields must be readable without justification.")
        visible[name].setdefault("metrics", {})[field] = metric
    for link in spec.get("links", []):
        source, via, label, target = (link[k] for k in ("source", "via", "label", "target"))
        if (source not in visible or target not in visible or via not in visible[source]["properties"]
                or not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]*", label)
                or label in visible[source]["properties"] or label in visible[source]["links"]):
            raise Refused("Check link names, visible objects and foreign keys.")
        visible[source]["links"][label] = dict(to=target, via=via)
    output = {}
    for index, (name, view) in enumerate(visible.items()):
        base = f"onto_input_{index}"
        if base in {n.lower() for n in objects}:
            raise Refused("Reserved input name.")
        obj = objects[name]
        output[base] = obj
        columns = ", ".join(f'"{field}"' for field in view["properties"])
        view["sql"] = f'SELECT {columns} FROM {base}'
        if column:
            view["sql"] += f""" WHERE CAST("{column}" AS VARCHAR) = '{value}'"""
        output[name] = view
    return json.dumps(dict(objects=output, purposes={purpose: dict(reads=sorted(reads))}, actions={}))


def setup(db):
    db.execute("""create table if not exists spaces(
        id text primary key, project text, name text, spec text, audience text, policy text,
        version text, unique(project,name))""")


def quality_query(policy, spec):
    rules = spec.get("quality", [])
    if not isinstance(rules, list) or len(rules) > 12:
        raise Refused("Choose up to twelve quality rules.")
    if not rules:
        return None
    objects = json.loads(policy)["objects"]
    checks = []
    for rule in rules:
        path = rule["field"]
        if path not in spec["reads"] or not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]*\.[a-zA-Z_][a-zA-Z0-9_]*",path):
            raise Refused("Choose a readable quality field with a simple name.")
        name, field = path.split(".")
        if "identifier" in objects[name]["properties"][field].get("tags", []):
            raise Refused("Quality fields must be readable without justification.")
        col = f'"{field}"'
        if rule["kind"] == "unique":
            count = f"COUNT({col}) - COUNT(DISTINCT {col})"
        elif rule["kind"] == "required":
            count = f"COUNT(CASE WHEN {col} IS NULL OR TRIM(CAST({col} AS VARCHAR)) = '' THEN 1 END)"
        elif rule["kind"] == "nonnegative":
            count = f"COUNT(CASE WHEN NOT COALESCE(TRY_CAST({col} AS DOUBLE) >= 0, false) THEN 1 END)"
        else:
            raise Refused("Unknown quality rule.")
        checks.append(f'SELECT {count} AS violations FROM "{name.lower()}"')
    return "SELECT CAST(SUM(violations) AS BIGINT) AS actual, CAST(0 AS BIGINT) AS expected FROM (" + " UNION ALL ".join(checks) + ") AS checks"


def verify(files, views, run):
    checks = []
    for policy, spec in views:
        sql = spec.get("reconcile", "")
        if not isinstance(sql, str) or len(sql) > 16384:
            raise Refused("Use a reconciliation query of up to 16384 characters.")
        quality = quality_query(policy, spec)
        if quality:
            checks.append((policy, spec["purpose"], quality, "Quality"))
        if sql:
            checks.append((policy, spec["purpose"], sql, "Reconciliation"))
    if checks and run(dict(files=files, checks=checks)).get("verified") is not True:
        raise Refused("Reconciliation did not complete.")


def edit(db, issuer, req, run):
    key = req["id"]
    project = db.execute("select ontology,files from projects where id=?", (key,)).fetchone()
    if not project:
        raise Refused("Project unavailable")
    raw, files = project
    if req["operation"] == "edit":
        spaces = [dict(id=i, name=n, spec=json.loads(s), version=v) for i,n,s,v in
                  db.execute("select id,name,spec,version from spaces where project=? order by name", (key,))]
        return dict(objects=schema(raw), workspaces=spaces)
    with db:
        db.execute("begin immediate")
        current = db.execute("select files from projects where id=? and ontology=?", (key,raw)).fetchone()
        if not current or current[0] != files:
            raise Refused("Project changed. Reopen the editor.")
        space = req.get("workspace")
        previous = {}
        if space:
            row = db.execute("select audience,version from spaces where project=? and id=?", (key,space)).fetchone()
            if not row or row[1] != req.get("version"):
                raise Refused("Workspace changed. Reopen the editor.")
            if req["operation"] == "unpublish":
                db.execute("delete from spaces where id=?", (space,))
                return {}
            previous = json.loads(row[0])
        elif req["operation"] == "unpublish":
            raise Refused("Choose a workspace.")
        elif db.execute("select count(*) from spaces where project=?", (key,)).fetchone()[0] >= 10:
            raise Refused("Limit of ten published workspaces per project.")
        name = req["name"].strip()
        if not name.isprintable() or not 1 <= len(name) <= 64:
            raise Refused("Choose a workspace name.")
        spec = req["spec"]
        if len(json.dumps(spec)) > 65536:
            raise Refused("Workspace definition too large.")
        policy = compile_policy(raw, spec)
        draft = req["operation"] == "validateWorkspace"
        if not draft:
            audience = members(issuer, spec["members"], previous)
        files = json.loads(files)
        verify(files, [(policy, spec)], run)
        try:
            result = run(dict(files=files, ontology=policy, purpose=spec["purpose"], tool="describe", args={}))
        except Refused:
            if spec.get("metrics"):
                raise Refused("Model validation failed. Check metric definitions, unique grain fields and IANA timezones.")
            raise
        if result["result"].get("isError"):
            raise Refused("Model validation failed.")
        if draft:
            return dict(valid=True)
        try:
            db.execute("""insert into spaces values(?,?,?,?,?,?,?)
                        on conflict(id) do update set name=excluded.name,spec=excluded.spec,
                        audience=excluded.audience,policy=excluded.policy,version=excluded.version""",
                       (space or uuid.uuid4().hex, key, name, json.dumps(spec), json.dumps(audience), policy, uuid.uuid4().hex))
        except sqlite3.IntegrityError:
            raise Refused("Choose a different workspace name.")
    return {}


def freshness(db, key):
    if db.execute("select 1 from sqlite_master where name='live'").fetchone() and db.execute("select 1 from live where project=?", (key,)).fetchone():
        return dict(live=True)
    if not db.execute("select 1 from sqlite_master where name='snapshots'").fetchone():
        return dict(warning="Snapshot age unknown")
    row = db.execute("select origin,built,warning from snapshots where project=?", (key,)).fetchone()
    if not row:
        return dict(warning="Snapshot age unknown")
    return dict(sourceAt=row[0], calculatedAt=row[1], warning=row[2])


def shared(root, viewer, req, run, issuer=None):
    import connected
    listing = req["operation"] == "list"
    items = []
    # shortcut: scan small per-owner catalogs until a shared membership index is needed.
    for path in root.glob("*.sqlite"):
        with closing(sqlite3.connect(path, timeout=5)) as db:
            if not db.execute("select 1 from sqlite_master where name='spaces'").fetchone():
                continue
            for i, name, spec, audience, project, key in db.execute(
                    "select s.id,s.name,s.spec,s.audience,p.name,p.id from spaces s join projects p on p.id=s.project"):
                if viewer not in json.loads(audience).values():
                    continue
                model = json.loads(spec)
                purpose = model["purpose"]
                if listing:
                    items.append(dict(id="shared-"+i, name=f"{project} / {name} · {purpose}", shared=True, verified=bool(model.get("reconcile")), **freshness(db, key)))
                elif req["id"] == "shared-"+i:
                    row = db.execute("""select p.files,s.policy,s.audience,s.spec from spaces s
                                        join projects p on p.id=s.project where s.id=?""", (i,)).fetchone()
                    if not row or viewer not in json.loads(row[2]).values():
                        raise Refused("Workspace unavailable")
                    run = connected.runner(db, key, issuer, path.stem, run)
                    info = freshness(db, key)
                    info["verified"] = bool(json.loads(row[3]).get("reconcile"))
                    return dict(**info, **run(dict(files=json.loads(row[0]), ontology=row[1], purpose=json.loads(row[3])["purpose"],
                                    tool=req["tool"], args=req["args"])))
    if listing:
        return items
    raise Refused("Workspace unavailable")
