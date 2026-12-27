"""Only operator-installed native projects may use mounts and source credentials."""
import json
from pathlib import Path
import re

from admin import Refused
import sources
import workspaces

REGISTRY = Path("private/engines.json")
ROOT = Path("engines")


def available(issuer, owner):
    result = {}
    for alias, entry in sources.registry(REGISTRY).items():
        if not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", alias) or entry["issuer"] != issuer:
            continue
        for subject, grant in entry["grants"].items():
            if workspaces.identity(issuer, subject) == owner:
                result["engine-"+alias] = (entry, grant)
    return result


def listing(issuer, owner):
    return [dict(id=key, name=key[7:], engine=True, purpose=grant["purpose"])
            for key, (_, grant) in available(issuer, owner).items()]


def handle(req, issuer, owner, worker):
    key = req["id"]
    access = available(issuer, owner).get(key)
    if not access:
        raise Refused("Live project unavailable.")
    entry, grant = access
    folder = ROOT / key[7:]
    if folder.is_symlink() or not folder.is_dir():
        raise Refused("Live project unavailable.")
    if req["operation"] != "read" or req["tool"] not in ("describe", "query", "get"):
        raise Refused("Operation unavailable.")
    args = req["args"]
    if not isinstance(args, dict) or len(json.dumps(args)) > 65536 or "run_id" in args:
        raise Refused("Invalid arguments.")
    payload = dict(engine=True, env=entry.get("env", {}), user=owner, purpose=grant["purpose"],
                   tool=req["tool"], args=args)
    return worker(payload, engine=folder, network=entry.get("network") is True)
