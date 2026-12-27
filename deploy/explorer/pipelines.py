"""Compile a bounded sequence of Explorer steps into a single native query."""
import json
import re

import yaml

from admin import Refused
import workspaces


def identifier(name):
    if not isinstance(name, str) or not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]{0,63}", name):
        raise Refused("Use simple column and object names.")
    return '"' + name + '"'


def build_sql(raw, spec):
    if len(json.dumps(spec)) > 12000 or not isinstance(spec["steps"],list) or len(spec["steps"]) > 12:
        raise Refused("Use up to twelve steps and a smaller definition.")
    schema = workspaces.schema(raw)
    names = {n.lower() for n in schema}
    if any(re.fullmatch("stage[0-9]+", n) for n in names):
        raise Refused("Pipeline steps reserve stage names such as stage0.")

    def table(name):
        if name not in schema:
            raise Refused("Choose a dataset in this project.")
        return identifier(name.lower())

    queries = ["SELECT * FROM " + table(spec["source"])]
    for i, step in enumerate(spec["steps"]):
        kind = step["kind"]
        source = f"stage{i}"
        if kind == "filter":
            op = step["op"]
            if op not in ("=", "<>", ">", ">=", "<", "<="):
                raise Refused("Unknown comparison.")
            value = step["value"].replace("'", "''")
            field = identifier(step["field"])
            if step.get("numeric"):
                field = f"CAST({field} AS DOUBLE)"
                if not re.fullmatch(r"-?[0-9]+(?:[.][0-9]+)?",value):
                    raise Refused("Enter a number to compare.")
            else:
                value = "'" + value + "'"
            sql = f"SELECT * FROM {source} WHERE {field} {op} {value}"
        elif kind == "join":
            right = table(step["table"])
            join = step["join"]
            if join not in ("LEFT","INNER"):
                raise Refused("Choose a left or inner join.")
            sql = (f'SELECT a.*, b.{identifier(step["field"])} AS {identifier(step["alias"])} '
                   f'FROM {source} a {join} JOIN {right} b ON a.{identifier(step["left"])} = b.{identifier(step["right"])}')
        elif kind == "aggregate":
            group = identifier(step["group"])
            fn = step["fn"]
            if fn not in ("COUNT","SUM","AVG","MIN","MAX"):
                raise Refused("Unknown aggregation.")
            arg = "*" if fn == "COUNT" else f'CAST({identifier(step["field"])} AS DOUBLE)'
            sql = f'SELECT {group}, {fn}({arg}) AS {identifier(step["alias"])} FROM {source} GROUP BY {group}'
        elif kind == "sql":
            sql = step["sql"].strip()
            if not re.match(r"(?i)^select\b",sql):
                raise Refused("Start the step with SELECT.")
        else:
            raise Refused("Unknown step.")
        queries.append(sql)
    stages = ",\n".join(f"stage{i} AS (\n{sql}\n)" for i,sql in enumerate(queries))
    sql = f"WITH {stages}\nSELECT * FROM stage{len(queries)-1}"
    if len(sql) > 16000:
        raise Refused("Shorten the pipeline SQL.")
    return sql


def export(db, key, destination):
    row = db.execute("""select p.ontology,o.ontology,t.object,t.sql from transforms t
        join pipelines v on v.project=t.project join projects p on p.id=t.input join projects o on o.id=t.project where t.project=?""",(key,)).fetchone()
    if not row:
        raise Refused("Pipeline unavailable.")
    raw, result, name, sql = row
    model = yaml.safe_load(raw)
    if name.lower() in {n.lower() for n in model["objects"]}:
        raise Refused("Choose a distinct output name.")
    output = yaml.safe_load(result)["objects"][name]
    output.pop("source")
    output["sql"] = sql
    model["objects"][name] = output
    targets = {"parquet":f"output/{name}.parquet", "sqlite":f"sqlite://./output/results.db#{name}"}
    if destination not in targets:
        raise Refused("Choose Parquet or SQLite.")
    model["objects"][name]["materialize"] = dict(target=targets[destination])
    return dict(yaml=yaml.safe_dump(model,sort_keys=False))


def publish(db, key, destination, run):
    row = db.execute("""select p.files,p.ontology,t.object from projects p
        join transforms t on t.project=p.id join pipelines v on v.project=p.id
        where p.id=?""", (key,)).fetchone()
    if not row:
        raise Refused("Choose an owned pipeline.")
    files, raw, name = row
    return write_result(json.loads(files),raw,name,destination,run)


def write_result(files,raw,name,destination,run):
    model = yaml.safe_load(raw)
    obj = model["objects"].pop(name)
    # Only the saved result enters the writer. Never run user SQL with write credentials.
    source = "published_input" if name.lower() != "published_input" else "saved_input"
    model["objects"][source] = obj
    model["objects"][name] = dict(key=obj["key"], properties=obj["properties"],
        sql=f"SELECT * FROM {source}", materialize=dict(target=destination["target"]))
    try:
        return run(dict(files=files, ontology=json.dumps(model),
                        writer=destination["env"]), network=True)
    except Exception:
        raise Refused("Publish failed. Check the destination before retrying.") from None
