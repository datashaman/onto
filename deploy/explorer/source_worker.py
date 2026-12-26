"""Read exactly one operator-configured source. This process accepts no browser SQL."""
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import parse_qs, urlsplit

LIMIT = 8 * 1024 * 1024


def identifier(value):
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", value):
        raise ValueError("invalid identifier")
    return value


def prepare(source, env):
    kind = source["kind"]
    name = identifier(source["object"])
    key = identifier(source["key"])
    if kind in ("postgres", "mysql"):
        url = source["url"]
        parsed = urlsplit(url)
        opts = parse_qs(parsed.query)
        if parsed.scheme != kind or not parsed.hostname or "socket" in opts or parsed.fragment:
            raise ValueError("invalid database URL")
        if kind == "postgres" and (opts.get("sslmode") != ["verify-full"] or set(opts) - {"sslmode", "sslrootcert"}):
            raise ValueError("require verified TLS")
        if "ca" in source:
            Path("/tmp/source-ca.pem").write_text(source["ca"])
        env["SOURCE_DATABASE_URL"] = url
        return [kind + "://source", "--schema", identifier(source["schema"]), "--table", name]
    if kind == "sheets":
        env["SOURCE_SPREADSHEET_ID"] = source["spreadsheet"]
        path = Path.cwd() / "account.json"
        path.write_text(json.dumps(source["account"]))
        path.chmod(0o600)
        env["SOURCE_SERVICE_ACCOUNT_FILE"] = str(path)
        return ["sheets://source", "--sheet", name, name + "=" + key]
    if kind != "s3" or not source["url"].startswith("s3://"):
        raise ValueError("unsupported connection")
    for k in ("AWS_REGION", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"):
        env[k] = source[k]
    if "AWS_SESSION_TOKEN" in source:
        env["AWS_SESSION_TOKEN"] = source["AWS_SESSION_TOKEN"]
    props = {identifier(f): {} for f in source["fields"]}
    obj = dict(source=source["url"], key=key, properties=props)
    if source.get("format"):
        obj["format"] = source["format"]
    Path("ontology.yaml").write_text(json.dumps(dict(objects={name: obj}, purposes={"local":dict(reads=["*"])}, actions={})))
    return None


def snapshot(source):
    env = {"PATH":os.environ["PATH"], "HOME":"/tmp", "TOKIO_WORKER_THREADS":"2"}
    args = prepare(source, env)
    if args:
        subprocess.run(["onto", "init", *args], env=env, stdout=subprocess.DEVNULL, check=True)
        path = Path("ontology.yaml")
        text = path.read_text()
        suffix = "purposes:\n  local:\n    reads: []\nactions: {}\n"
        if not text.endswith(suffix):
            raise ValueError("unexpected policy")
        path.write_text(text[:-len(suffix)] + suffix.replace("[]", '["*"]'))
    name = source["object"]
    cols = ", ".join('"' + identifier(f) + '"' for f in source["fields"])
    sql = f'SELECT {cols} FROM "{name.lower()}"'
    return materialize(name, sql, env)


def materialize(name, sql, env=None):
    with tempfile.TemporaryFile() as output:
        subprocess.run(["onto", "query", "local", sql, "Hosted project import", "--format", "ndjson"],
                       env=env, stdout=output, check=True)
        if not 0 < output.tell() <= LIMIT:
            raise ValueError("empty or oversized result")
        output.seek(0)
        return {name+".json":base64.b64encode(output.read()).decode()}


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        os.chdir(folder)
        print(json.dumps(dict(files=snapshot(json.load(sys.stdin)))))
