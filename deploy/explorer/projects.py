"""Authenticated private projects. Only the disposable worker parses user files."""
import base64
import hashlib
import io
import zipfile
from contextlib import closing, ExitStack
import relay
import workspaces
import sources
import engines
import connected
import pipelines
import operations
import time
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import uuid

import yaml
from admin import CLIENT, POLICY, Refused, authenticate

ROOT = Path("projects")
LIMIT = 8 * 1024 * 1024
MAX_PACKET = 12 * 1024 * 1024


def worker(payload, *, connector=False, engine=None, network=False, inputs=None, public=None):
    if "native" in payload and (connector or engine or network or inputs or public):
        raise Refused("Native uploads require an isolated worker.")
    # Only operator-managed destinations can use bridge networking.
    cmd = ["docker", "run", "--rm", "-i", "--network=bridge" if connector or network else "--network=none", "--read-only", "--cap-drop=ALL",
           "--security-opt=no-new-privileges", "--pids-limit=64", "--memory=768m", "--cpus=1",
           "--log-driver=none", "--tmpfs=/tmp:rw,noexec,nosuid,size=96m", "onto-project:1.47.1"]
    if inputs:
        cmd[4:4] = ["--mount", f"type=bind,src={inputs.absolute()},dst=/inputs,readonly"]
    if engine:
        root = engine.absolute()
        state = root / ".onto"
        if state.is_symlink() or not state.is_dir():
            raise Refused("Missing engine state directory.")
        if payload.get("job") == "refresh":
            output = root / "output"
            if output.is_symlink() or not output.is_dir():
                raise Refused("Missing engine output directory.")
            cmd[4:4] = ["--mount", f"type=bind,src={output},dst=/engine/output"]
        cmd[4:4] = ["--mount", f"type=bind,src={root},dst=/engine,readonly",
                    "--mount", f"type=bind,src={state},dst=/engine/.onto"]
    if connector:
        cmd[4:4] = ["--entrypoint", "timeout"]
        cmd.extend(["-k", "2", "35", "python3", "-B", "/source_worker.py"])
    with ExitStack() as stack, tempfile.TemporaryFile() as out:
        if public:
            if connector or network or inputs or engine:
                raise Refused("Public database workers must be isolated.")
            host, endpoint = public
            folder = stack.enter_context(tempfile.TemporaryDirectory(dir=ROOT.absolute()))
            sock = Path(folder) / "db.sock"
            stack.enter_context(relay.listen(str(sock), endpoint))
            sock.chmod(0o666)  # Inside a host-private directory, mounted only into this worker.
            cmd[4:4] = ["--add-host", host+":127.0.0.1", "--mount", f"type=bind,src={sock},dst=/db.sock,readonly"]
            payload = dict(payload, relay=True)
        result = subprocess.run(cmd, input=json.dumps(payload).encode(), stdout=out,
                                stderr=subprocess.DEVNULL, timeout=60)
        limit = MAX_PACKET if connector or "sql" in payload or "archive" in payload else 2 * 1024 * 1024
        if "artifact" in payload or ("native" in payload and payload.get("job") == "refresh"):
            limit = 44 * 1024 * 1024  # Base64 plus JSON for a 32 MiB download.
        if result.returncode or out.tell() > limit:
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


def transform(db, recipe, issuer, owner):
    source, sql, name, key = recipe
    if not all(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", field) for field in (name, key)):
        raise Refused("Choose a simple object name and key column.")
    if not isinstance(sql, str) or not 1 <= len(sql) <= 16384 or sql.lstrip().startswith("-"):
        raise Refused("Use a read-only query up to 16384 characters.")
    row = db.execute("select files,ontology from projects where id=?", (source,)).fetchone()
    if not row:
        raise Refused("Input project unavailable.")
    run = connected.runner(db, source, issuer, owner, worker)
    result = run(dict(files=json.loads(row[0]), ontology=row[1], sql=sql, object=name))
    sensitive = any(obj["identifiers"] for obj in workspaces.schema(row[1]).values())
    return dict(files=result["files"], keys=[name+"="+key], sensitive=sensitive)


class NativeLoader(yaml.SafeLoader):
    def construct_mapping(self, node, deep=False):
        mapping = super().construct_mapping(node, deep)
        if len(mapping) != len(node.value) or not all(isinstance(k, str) for k in mapping):
            raise ValueError
        return mapping


def native(raw):
    # Only accept a small tree. Never pass arbitrary YAML or source paths to the engine.
    try:
        if not isinstance(raw, str) or len(raw.encode()) > 131072:
            raise ValueError
        depth = 0
        for event in yaml.parse(raw, Loader=yaml.SafeLoader):
            if getattr(event, "anchor", None) or getattr(event, "tag", None):
                raise ValueError
            depth += isinstance(event, yaml.events.CollectionStartEvent)
            depth -= isinstance(event, yaml.events.CollectionEndEvent)
            if depth > 12:
                raise ValueError
        model = yaml.load(raw, Loader=NativeLoader)
        objects = model["objects"]
        keys = [f"{name}={obj['key']}" for name, obj in objects.items()]
        return model, keys
    except (ValueError, TypeError, KeyError, AttributeError, yaml.YAMLError):
        raise Refused("Choose a simple ontology.yaml with file objects and keys (128 KiB maximum).")


def imported_policy(model, generated):
    expected = yaml.safe_load(generated)
    for name, obj in expected["objects"].items():
        supplied = model["objects"].get(name)
        if not isinstance(supplied, dict) or not isinstance(supplied.get("properties"), dict):
            raise Refused("Match each object to its uploaded file.")
        if "links" in supplied:
            links = supplied["links"]
            if not isinstance(links, dict):
                raise Refused("Invalid links.")
            for label, link in links.items():
                if (not isinstance(label, str) or not isinstance(link, dict)
                        or not all(isinstance(v, str) for v in link.values())
                        or set(link) != {"to", "via"} or link["to"] not in expected["objects"]
                        or link["via"] not in obj["properties"]):
                    raise Refused("Link to an uploaded object through an existing field.")
            obj["links"] = links
        for field, props in obj["properties"].items():
            if supplied.get("properties", {}).get(field) == {"tags": ["identifier"]}:
                props["tags"] = ["identifier"]
    if model != expected:
        raise Refused("Match the discovered files, fields and local read-all policy. Use a managed project for other policies or sources.")
    return yaml.safe_dump(expected, sort_keys=False)


def discover(data, recipe):
    if "ontology" in data:
        model, keys = native(data["ontology"])
        data = dict(data, keys=keys)
    files, keys = upload(data)
    result = worker(dict(files=files, keys=keys))
    if "ontology" in data:
        result["ontology"] = imported_policy(model, result["ontology"])
        check = worker(dict(files=files, ontology=result["ontology"], tool="describe", args={}))
        if check["result"].get("isError"):
            raise Refused("Cannot open the imported ontology.")
        result["summary"] = "Native file model verified."
    if recipe and data["sensitive"]:
        # SQL can rename identifiers. Protect every output column without guessing lineage.
        policy = yaml.safe_load(result["ontology"])
        for obj in policy["objects"].values():
            for field in obj["properties"].values():
                field["tags"] = ["identifier"]
        result["ontology"] = json.dumps(policy)
    return files, result


def snapshot(db, key, source=None, failure=None):
    if failure:
        db.execute("update snapshots set warning=? where project=?", ("Refresh failed", key))
    elif source and not db.execute("select 1 from live where project=?", (source,)).fetchone():
        db.execute("""insert or replace into snapshots
                      select ?,origin,current_timestamp,
                      case when warning='Refresh failed' then 'Upstream refresh failed' else warning end
                      from snapshots where project=?""", (key, source))
    else:
        db.execute("insert or replace into snapshots values(?,current_timestamp,current_timestamp,null)", (key,))
    db.execute("""with recursive dependents(id) as (
        select project from transforms where input=?
        union select project from transforms join dependents on input=dependents.id)
        update snapshots set warning=? where project in dependents""",
        (key, "Upstream refresh failed" if failure else "Newer input available"))


def result_revision(db, key):
    row = db.execute("select files from projects where id=?", (key,)).fetchone()
    if not row:
        raise Refused("Pipeline unavailable.")
    return hashlib.sha256(row[0].encode()).hexdigest()


def native_source(db,issuer,owner,alias,fetch):
    if not alias.startswith("live:"):
        if alias not in sources.available(issuer,owner):
            raise Refused("Connection unavailable.")
        return alias, sources.fetch(issuer,owner,alias,worker)["files"] if fetch else {}
    _, project, name = alias.split(":",2)
    row = db.execute("select ontology from projects join live on id=project where id=?",(project,)).fetchone()
    if not row or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}",name):
        raise Refused("Live dataset unavailable.")
    schema = workspaces.schema(row[0]).get(name)
    if not schema or schema["identifiers"]:
        raise Refused("Use a live dataset without identifier fields.")
    run = connected.runner(db,project,issuer,owner,worker)
    if not fetch:
        return "live", {}
    fields = ", ".join('"'+field.replace('"','""')+'"' for field in schema["fields"])
    sql = f'SELECT {fields} FROM "{name.lower()}"'
    files = run(dict(ontology=row[0],sql=sql,object=name))["files"]
    return "live",files


def private_run(db,issuer, owner, archive, purpose, aliases, **task):
    # Materialize authorized inputs separately. Never pass credentials to uploaded code.
    inputs = {}
    total = 0
    for alias in aliases:
        folder,files = native_source(db,issuer,owner,alias,True)
        if inputs.setdefault(folder,{}).keys() & files.keys():
            raise Refused("Choose distinct input file names.")
        total += sum(map(len, files.values()))
        if total > 12*1024*1024:
            raise Refused("Reduce the combined size of the selected sources.")
        inputs[folder].update(files)
    return worker(dict(native=archive, purpose=purpose, sources=inputs, **task))


def native_project(db, req, issuer, owner, trigger):
    key, op = req["id"], req["operation"]
    row = db.execute("select archive,purpose,aliases from native where id=?", (key,)).fetchone()
    if not row:
        raise Refused("Native project unavailable.")
    archive, purpose, aliases = row
    if op == "delete":
        with db:
            for table in ("schedules","refresh_history","monitors"):
                db.execute(f"delete from {table} where project=?", (key,))
            db.execute("delete from native where id=?", (key,))
        return {}
    if op == "schedule":
        with db:
            engines.schedule(db,key,req["hours"])
        return {}
    if op == "publishNative":
        destination = connected.writers(issuer,owner).get(req.get("destination"))
        if not destination or connected.pin(destination)!=req.get("pin"):
            raise Refused("Destination unavailable or changed. Reload Explorer.")
        with db:
            db.execute("begin immediate")
            result = db.execute("select output from native where id=? and revision=?",
                                (key,req["revision"])).fetchone()
            for alias in json.loads(aliases):
                native_source(db,issuer,owner,alias,False)
            if not result:
                raise Refused("Build changed or source unavailable. Review the project again.")
            # This ZIP was generated by the worker. Never unpack the original upload on the host.
            with zipfile.ZipFile(io.BytesIO(result[0])) as output:
                paths = [p for p in output.infolist() if p.filename.endswith(".parquet")]
                if len(paths)!=1 or paths[0].file_size>LIMIT:
                    raise Refused("Publish one Parquet result up to 8 MiB.")
                data = base64.b64encode(output.read(paths[0])).decode()
            files, info = discover(dict(files={"Result.parquet":data},keys=["Result="+engines.field(req,"key")]),None)
            return pipelines.write_result(files,info["ontology"],"Result",destination,worker)
    if op == "downloadBuild":
        output = db.execute("select output from native where id=?", (key,)).fetchone()[0]
        if not output:
            raise Refused("Build the project first.")
        return dict(name="output.zip",data=base64.b64encode(output).decode())
    if op == "exportProject":
        return dict(name="project.zip",data=archive)
    if op == "read" and req["tool"] in ("describe","query","get"):
        args = req["args"]
        if not isinstance(args,dict) or "run_id" in args or len(json.dumps(args))>65536:
            raise Refused("Invalid arguments.")
        task = dict(tool=req["tool"],args=args)
    elif op in ("plan","test","refresh"):
        task = dict(job=op)
    elif op in ("compare","discover"):
        task = dict(control=op,params=[engines.field(req,k) for k in ("left","right")] if op=="compare" else [])
    else:
        raise Refused("Operation unavailable for uploaded projects.")
    started = time.monotonic()
    status = "Build failed"
    try:
        reply = private_run(db,issuer,owner,archive,purpose,json.loads(aliases),**task)
        if op == "refresh":
            output = base64.b64decode(reply.pop("output"),validate=True)
            db.execute("update native set output=?,revision=?,built=current_timestamp where id=?", (output,uuid.uuid4().hex,key))
            status = "Succeeded"
        return reply
    finally:
        if op == "refresh":
            with db:
                operations.record(db,key,trigger,status,started)


def handle(db, req, issuer, owner, scheduled):
    op = req["operation"]
    trigger = scheduled or "Manual"
    if op == "activity":
        rows = db.execute("select time,operation from activity where project=? order by rowid desc limit 100", (req["id"],))
        return dict(events=[dict(time=t,operation=o) for t,o in rows])
    if str(req.get("id","")).startswith("native-"):
        return native_project(db,req,issuer,owner,trigger)
    if op == "monitor":
        hours = req["hours"]
        if type(hours) is not int or not 0 <= hours <= 8760:
            raise Refused("Choose zero to 8760 hours.")
        with db:
            if not db.execute("""insert into monitors(project,max_hours)
                    select id,nullif(?,0) from projects where id=? and
                    (id in (select project from transforms) or id in (select project from connections))
                    on conflict(project) do update set max_hours=excluded.max_hours""",(hours,req["id"])).rowcount:
                raise Refused("Choose a refreshable project.")
        return {}
    if op in ("inspect", "preview", "register", "rotate"):
        return connected.handle(db, req, issuer, owner, worker)
    if str(req.get("id", "")).startswith("engine-"):
        return engines.handle(db, req, issuer, owner, worker, trigger)
    if op in ("edit", "publish", "unpublish", "validateWorkspace"):
        return workspaces.edit(db, issuer, req, worker if op in ("edit","unpublish") else connected.runner(db, req["id"], issuer, owner, worker))
    if op == "publishPipeline":
        entry = connected.writers(issuer,owner).get(req["destination"])
        if not entry or connected.pin(entry) != req.get("pin"):
            raise Refused("Destination unavailable or changed. Reload Explorer.")
        key = req["id"]
        with db:
            db.execute("begin immediate")
            info = workspaces.freshness(db,key)
            if info.get("warning") or operations.expired(db,key) or result_revision(db,key) != req["revision"]:
                raise Refused("Snapshot stale or changed. Refresh and review it before publishing.")
            return pipelines.publish(db,key,entry,worker)
    if op == "exportProject":
        row = db.execute("""select files,ontology from projects where id=?
            and id not in (select project from live)
            and id not in (select project from connections)
            and id not in (select project from transforms)""", (req["id"],)).fetchone()
        if not row:
            raise Refused("Choose your own uploaded file project.")
        return worker(dict(files=json.loads(row[0]), ontology=row[1], archive=True))
    if op in ("exportPipeline", "buildPipeline"):
        recipe = pipelines.export(db, req["id"], req["destination"])
        if op == "exportPipeline":
            return recipe
        source, files = db.execute("""select t.input,p.files from transforms t join projects p
            on p.id=t.input where t.project=?""", (req["id"],)).fetchone()
        run = connected.runner(db, source, issuer, owner, worker)
        return run(dict(files=json.loads(files),ontology=recipe["yaml"],artifact=req["destination"]))
    if op in ("pipeline", "sample"):
        row = db.execute("select ontology,files from projects where id=?", (req["id"],)).fetchone()
        if not row:
            raise Refused("Input project unavailable.")
        if op == "pipeline":
            return dict(objects=workspaces.schema(row[0]))
        sql = pipelines.build_sql(row[0], req["pipeline"])
        run = connected.runner(db, req["id"], issuer, owner, worker)
        reply = run(dict(files=json.loads(row[1]),ontology=row[0],tool="query",
                         args=dict(sql=sql+" LIMIT 10",format="json",justification=req.get("justification",""))))
        if reply["result"].get("isError"):
            raise Refused("Preview failed. Check columns, types and SQL.")
        return dict(rows=json.loads(reply["result"]["content"][0]["text"]),sql=sql)
    if op == "list":
        catalog = sources.available(issuer, owner)
        live = dict(db.execute("select project,target from live"))
        inputs = {alias:dict(label=alias,path=f"connections/{alias}/{src['object']}.json")
                  for alias,src in catalog.items()}
        for project,label,raw in db.execute("select id,name,ontology from projects join live on id=project"):
            for name,schema in workspaces.schema(raw).items():
                if not schema["identifiers"] and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}",name):
                    inputs[f"live:{project}:{name}"] = dict(label=label,path=f"connections/live/{name}.json")
        items = engines.listing(db, issuer, owner)
        for key,name,purpose,aliases,built,revision,hours,due,status in db.execute("""
                select id,name,purpose,aliases,built,revision,hours,due,status
                from native left join schedules on project=id"""):
            items.append(dict(id=key,name=name,native=True,engine=True,operate=True,compare=True,
                              discover=True,purpose=purpose,aliases=json.loads(aliases),calculatedAt=built,revision=revision,
                              hours=hours or 0,due=due,status=status))
        for k, n, alias, at, source, sql, obj, key, built, hours, due, status in db.execute("""
                select id,name,alias,c.refreshed,input,sql,object,t.key,t.refreshed,hours,due,status
                from projects left join connections c on c.project=id
                left join transforms t on t.project=id left join schedules s on s.project=id order by name"""):
            item = dict(id=k, name=n)
            if k in live:
                item.update(live=True, target=live[k])
            if alias:
                item.update(connection=alias, refreshed=at)
            if source:
                item.update(transform=dict(input=source, sql=sql, object=obj, key=key), refreshed=built)
                spec = db.execute("select spec from pipelines where project=?", (k,)).fetchone()
                if spec:
                    item["pipeline"] = json.loads(spec[0])
            if k not in live:
                item.update(workspaces.freshness(db, k))
            if hours:
                item.update(hours=hours, due=due, status=status)
            items.append(item)
        operations.annotate(db,items)
        items.extend(workspaces.shared(ROOT, owner, req, worker, issuer))
        for item in items:
            item["kind"] = ("workspace" if item.get("shared") else "managed" if item.get("engine")
                            else "live" if item.get("live") else "snapshot")
        writers = {k:dict(target=v["target"],pin=connected.pin(v)) for k,v in connected.writers(issuer,owner).items()}
        if writers:
            for item in items:
                if item.get("pipeline"):
                    item["revision"] = result_revision(db, item["id"])
        return dict(nativeInputs=inputs,writers=writers,targets=connected.catalog(issuer, owner), connections={k:v["kind"] for k,v in catalog.items()},
                    projects=items)
    if op == "create":
        name = req["name"].strip()
        if not name.isprintable() or not 1 <= len(name) <= 64:
            raise Refused("Choose a project name of up to 64 characters.")
        alias = req.get("connection")
        recipe = None
        if "transform" in req:
            if alias:
                raise Refused("Choose one input.")
            t = req["transform"]
            if "pipeline" in req:
                row = db.execute("select ontology from projects where id=?", (t["input"],)).fetchone()
                if not row or t["object"].lower() in {n.lower() for n in workspaces.schema(row[0])}:
                    raise Refused("Choose an owned project and a new output object name.")
                t["sql"] = pipelines.build_sql(row[0], req["pipeline"])
            recipe = tuple(t[k] for k in ("input", "sql", "object", "key"))
        with db:
            db.execute("begin immediate")
            if db.execute("select (select count(*) from projects)+(select count(*) from native)").fetchone()[0] >= 10:
                raise Refused("Delete a project before adding another. Limit 10.")
            if db.execute("select 1 from projects where name=? union select 1 from native where name=?", (name,name)).fetchone():
                raise Refused("Choose a different project name.")
            if "native" in req:
                archive, purpose = req["native"], engines.field(req,"purpose")
                aliases = req.get("aliases",[])
                if (alias or recipe or not isinstance(archive,str) or len(archive)>11200000
                        or not isinstance(aliases,list) or len(aliases)>4
                        or not all(isinstance(a,str) for a in aliases) or len(set(aliases))!=len(aliases)):
                    raise Refused("Choose one ZIP and up to four source connections.")
                private_run(db,issuer,owner,archive,purpose,aliases,tool="describe",args={})
                key = "native-"+uuid.uuid4().hex
                db.execute("insert into native(id,name,purpose,archive,aliases) values(?,?,?,?,?)",
                           (key,name,purpose,archive,json.dumps(aliases)))
                return dict(id=key,summary="Native project saved. Builds run in isolation.")
            data = transform(db, recipe, issuer, owner) if recipe else sources.fetch(issuer, owner, alias, worker) if alias else req
            files, result = discover(data, recipe)
            key = uuid.uuid4().hex
            db.execute("insert into projects values(?,?,?,?)", (key, name, json.dumps(files), result["ontology"]))
            if alias:
                db.execute("insert into connections(project,alias) values(?,?)", (key, alias))
            if recipe:
                db.execute("insert into transforms(project,input,sql,object,key) values(?,?,?,?,?)", (key,*recipe))
                if "pipeline" in req:
                    db.execute("insert into pipelines values(?,?)", (key,json.dumps(req["pipeline"])))
            snapshot(db, key, recipe[0] if recipe else None)
        return dict(id=key, summary=result["summary"])
    key = req["id"]
    if op in ("refresh", "schedule"):
        with db:
            db.execute("begin immediate")
            row = db.execute("""select ontology,alias,input,sql,object,t.key from projects
                left join connections c on c.project=id left join transforms t on t.project=id
                where id=? and (alias is not null or input is not null)""", (key,)).fetchone()
            if not row:
                raise Refused("Refresh unavailable.")
            if op == "schedule":
                engines.schedule(db, key, req["hours"])
                return {}
            ontology, alias, *fields = row
            recipe = None if alias else fields
            started = time.monotonic()
            failure = None
            stage = "SQL calculation" if recipe else "Source import"
            try:
                if scheduled and recipe and (workspaces.freshness(db,recipe[0]).get("warning")
                                             or operations.expired(db,recipe[0])):
                    stage = "Blocked by input"
                    raise Refused(stage)
                data = transform(db, recipe, issuer, owner) if recipe else sources.fetch(issuer, owner, alias, worker)
                stage = "Discovery"
                files, result = discover(data, recipe)
                stage = "Schema change"
                if result["ontology"] != ontology:
                    raise Refused("Schema changed. Import a new project and review its permissions.")
                stage = "Reconciliation"
                views = db.execute("select policy,spec from spaces where project=?", (key,))
                workspaces.verify(files, ((policy, json.loads(spec)) for policy, spec in views), worker)
            except Exception as error:
                failure = error
                outcome = stage if stage in ("Schema change","Blocked by input") else stage + " failed"
                snapshot(db, key, failure=True)
            else:
                db.execute("update projects set files=? where id=?", (json.dumps(files),key))
                table = "connections" if alias else "transforms"
                db.execute(f"update {table} set refreshed=current_timestamp where project=?", (key,))
                snapshot(db, key, recipe[0] if recipe else None)
                outcome = "Stale input" if workspaces.freshness(db, key).get("warning") else "Succeeded"
            operations.record(db,key,trigger,outcome,started)
        if failure:
            raise failure
        return {}
    if op == "delete":
        with db:
            db.execute("begin immediate")
            if db.execute("select 1 from transforms where input=?", (key,)).fetchone():
                raise Refused("Delete dependent SQL projects first.")
            db.execute("delete from snapshots where project=?", (key,))
            db.execute("delete from monitors where project=?", (key,))
            db.execute("delete from refresh_history where project=?", (key,))
            db.execute("delete from schedules where project=?", (key,))
            db.execute("delete from pipelines where project=?", (key,))
            db.execute("delete from transforms where project=?", (key,))
            db.execute("delete from live where project=?", (key,))
            db.execute("delete from connections where project=?", (key,))
            db.execute("delete from spaces where project=?", (key,))
            if db.execute("delete from projects where id=?", (key,)).rowcount != 1:
                raise Refused("Project unavailable")
        return {}
    if op != "read" or req["tool"] not in ("describe", "query", "get") or len(json.dumps(req["args"])) > 65536:
        raise Refused("Read-only project")
    if key.startswith("shared-"):
        return workspaces.shared(ROOT, owner, req, worker, issuer)
    row = db.execute("select files,ontology from projects where id=?", (key,)).fetchone()
    if not row:
        raise Refused("Project unavailable")
    run = connected.runner(db, key, issuer, owner, worker)
    info = workspaces.freshness(db, key)
    return dict(**info, **run(dict(files=json.loads(row[0]), ontology=row[1], tool=req["tool"], args=req["args"])))


def projects(issuer, subject, req, *, scheduled=False, client=None):
    owner = workspaces.identity(issuer, subject)
    with closing(sqlite3.connect(ROOT / (owner + ".sqlite"), timeout=10)) as db:
        db.execute("pragma secure_delete=on")
        db.execute("create table if not exists projects(id text primary key,name text unique,files text,ontology text)")
        db.execute("""create table if not exists native(id text primary key,name text unique,purpose text,
                      archive text,aliases text,output blob,revision text,built text)""")
        db.execute("create table if not exists activity(time text default current_timestamp, project text, operation text)")
        db.execute("create table if not exists connections(project text primary key,alias text,refreshed text default current_timestamp)")
        db.execute("""create table if not exists transforms(project text primary key,input text,sql text,
                      object text,key text,refreshed text default current_timestamp)""")
        db.execute("create table if not exists schedules(project text primary key,hours integer,due text,status text)")
        db.execute("create table if not exists live(project text primary key,target text,token blob)")
        db.execute("create table if not exists pipelines(project text primary key,spec text)")
        workspaces.setup(db)
        if not db.execute("select 1 from sqlite_master where name='snapshots'").fetchone():
            with db:
                db.execute("begin immediate")
                db.execute("create table if not exists snapshots(project text primary key,origin text,built text,warning text)")
                db.execute("""create table if not exists refresh_history(
                              project text,time text default current_timestamp,trigger_kind text,outcome text)""")
                db.execute("""insert or ignore into snapshots select id,c.refreshed,coalesce(t.refreshed,c.refreshed),
                              case when s.status='Failed' then 'Refresh failed'
                                   when t.project is not null then 'Input version unknown' end
                              from projects left join transforms t on t.project=id
                              left join connections c on c.project=id left join schedules s on s.project=id""")
        operations.setup(db)
        result = handle(db, req, issuer, owner, scheduled)
        op = req["operation"]
        if op not in ("list", "activity"):
            event = req["tool"] if op == "read" else op
            if client:
                event = f"MCP {client} · {event}"
            with db:
                db.execute("insert into activity(project,operation) values(?,?)",
                           (result["id"] if op in ("create","register") else req["target"] if op in ("inspect","preview") else req["id"], event))
                db.execute("delete from activity where rowid <= (select max(rowid) - 10000 from activity)")
        return result


CLIENTS = Path("private/project-clients.json")
READ_TOOLS = {
    "describe": ("Describe the objects and fields visible to this project identity.", [], []),
    "query": ("Run read-only DataFusion SQL. Use lowercase table names.", ["sql"], ["format","justification"]),
    "get": ("Read a record by object name and key.", ["object","key"], ["justification"]),
}


def project_mcp(token, security, request):
    client, key, rpc = request["client"], request["id"], request["rpc"]
    subject = authenticate(token, security, client)
    issuer = security["issuer"]
    grants = sources.registry(CLIENTS).get(client, [])
    if client == CLIENT or not any(g["issuer"] == issuer and g["subject"] == subject
                                   and g["project"] == key for g in grants):
        raise Refused("Access denied")
    def call(**kw):
        return projects(issuer, subject, kw, client=client)
    if not any(item["id"] == key for item in call(operation="list")["projects"]):
        raise Refused("Access denied")
    method, params = rpc.get("method"), rpc.get("params", {})
    result = {}
    if method == "initialize":
        version = params.get("protocolVersion")
        if version not in ("2025-03-26","2025-06-18","2025-11-25"):
            version = "2025-11-25"
        result = dict(protocolVersion=version, capabilities=dict(tools={}),
                      serverInfo=dict(name="onto-project", version="1"))
    elif method == "tools/list":
        tools = []
        for name, (description, required, optional) in READ_TOOLS.items():
            props = {k:dict(type="string") for k in required+optional}
            if "format" in props:
                props["format"]["enum"] = ["json","table"]
            tools.append(dict(name=name, description=description, annotations=dict(readOnlyHint=True),
                              inputSchema=dict(type="object", properties=props, required=required, additionalProperties=False)))
        result = dict(tools=tools)
    elif method == "tools/call":
        name, args = params.get("name"), params.get("arguments", {})
        if not isinstance(name,str) or name not in READ_TOOLS or not isinstance(args,dict):
            return dict(error=dict(code=-32602,message="Choose a project read tool."))
        _, required, optional = READ_TOOLS[name]
        if (not set(required) <= args.keys() <= set(required+optional)
                or not all(isinstance(v,str) for v in args.values()) or args.get("format","json") not in ("json","table")):
            return dict(error=dict(code=-32602,message="Invalid tool arguments."))
        try:
            result = call(operation="read", id=key, tool=name, args=args)["result"]
        except Refused:
            result = dict(isError=True, content=[dict(type="text",text="Read unavailable. Check access and arguments.")])
    elif method not in ("ping", "notifications/initialized"):
        return dict(error=dict(code=-32601,message="Method unavailable."))
    return dict(result=result)


def main():
    raw = sys.stdin.buffer.readline(MAX_PACKET + 1)
    if len(raw) > MAX_PACKET:
        raise Refused("Upload too large")
    packet = json.loads(raw)
    security = yaml.safe_load(POLICY.read_text())["security"]
    if packet["request"].get("operation") == "projectMcp":
        return dict(mcp=project_mcp(packet["token"], security, packet["request"]))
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
