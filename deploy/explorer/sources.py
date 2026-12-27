"""Private connector registry. A browser can select an alias, never override its target."""
import json
from pathlib import Path
import re
import stat

import workspaces
from admin import Refused

REGISTRY = Path("private/sources.json")


def registry(path):
    if not path.exists():
        return {}
    mode = path.lstat().st_mode
    if not stat.S_ISREG(mode) or mode & 0o077:
        raise Refused("Connection registry must be private.")
    return json.loads(path.read_text())


def available(issuer, owner):
    entries = registry(REGISTRY)
    return {alias: entry for alias, entry in entries.items()
            if re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", alias)
            and entry["kind"] in ("postgres", "mysql", "s3", "sheets")
            and any(workspaces.identity(issuer, subject) == owner for subject in entry["subjects"])}


def fetch(issuer, owner, alias, run):
    entry = available(issuer, owner).get(alias)
    if not entry:
        raise Refused("Connection unavailable")
    source = {k:v for k,v in entry.items() if k != "subjects"}
    try:
        files = run(source, connector=True)["files"]
    except Exception:
        raise Refused("Import failed. Check the source, read permissions, keys and 8 MiB limit.")
    return dict(files=files, keys=[source["object"]+"="+source["key"]])
