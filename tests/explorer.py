"""Run the local explorer in Chrome against disposable projects. See docs/validation.md."""

import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

from local import ROOT, serve
from relational import schema


def check(project, purpose, scenario=None, **settings):
    with serve(binary, project, purpose, **settings) as (url, token, _, _):
        subprocess.run(
            ["node", ROOT / "tests/explorer.cjs", scenario or ("limited" if settings else purpose), url],
            input=token, text=True, check=True, timeout=60, env=os.environ,
        )


binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp)
    workbook = project / "operations.xlsx"
    shutil.copyfile(ROOT / "tests/operations.xlsx", workbook)
    subprocess.run([binary, "init", "./operations.xlsx"], cwd=project, env={"PATH": os.environ["PATH"]}, check=True)
    output = project / "export.yaml"
    workbook.unlink()
    with serve(binary, project, author=True) as (url, token, _, _):
        subprocess.run(["node", ROOT / "tests/author.cjs", url, output, "sheet"],
                       input=token, text=True, check=True, timeout=60)
    output.replace(project / "ontology.yaml")
    shutil.copyfile(ROOT / "tests/operations.xlsx", workbook)
    check(project, "local", "sheet")
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp)
    db = sqlite3.connect(project / "business.db")
    db.executescript(schema)
    db.close()
    subprocess.run([binary, "init", "sqlite://./business.db", "--table", "orders", "--table", "customers"],
                   cwd=project, env={"PATH":os.environ["PATH"]}, check=True)
    output = project / "export.yaml"
    (project / "business.db").rename(project / "offline.db")
    with serve(binary, project, author=True) as (url, token, _, _):
        subprocess.run(["node", ROOT / "tests/author.cjs", url, output, "database"],
                       input=token, text=True, check=True, timeout=60)
    output.replace(project / "ontology.yaml")
    (project / "offline.db").rename(project / "business.db")
    check(project, "local", "database")
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp) / "listings"
    shutil.copytree(ROOT / "examples/listings", project)
    (project / "data/visits.csv").write_text("visit_id,listing_id,contact\nV1,1,visitor@example.test\n")
    output = Path(tmp) / "ontology.yaml"
    with serve(binary, project, author=True) as (url, token, _, _):
        subprocess.run(["node", ROOT / "tests/author.cjs", url, output], input=token, text=True, check=True, timeout=60)
    output.replace(project / "ontology.yaml")
    check(project, "listing-maintenance", "authored")
    env = {"PATH": os.environ["PATH"]}
    subprocess.run([binary, "doctor", "--connect"], cwd=project, env=env, check=True)
    visit = json.loads(subprocess.check_output([binary, "get", "listing-maintenance", "Visit", "V1"], cwd=project, env=env))
    assert "contact" not in visit and str(visit["listing"]["listing_id"]) == "1"
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp)
    editable = project / "editable"
    editable.mkdir()
    env = {"PATH": os.environ["PATH"]}
    subprocess.run([binary, "init", "--playground"], cwd=editable, env=env, check=True)
    subprocess.run([binary, "snapshot", "create"], cwd=editable, env=env, check=True)
    check(editable, "local", "playground")
    history = subprocess.check_output([binary, "history", "Listing", "1"], cwd=editable, env=env)
    assert len(json.loads(history)) == 2
    check(editable, "local", "timeline")
    source = editable / "data/Listing.csv"
    source.write_text(source.read_text().replace("120000", "130000").replace("150000", "140000"))
    subprocess.run([binary, "act", "local", "CorrectPrice", "2", '{"price":"155000"}', "new"],
                   cwd=editable, env=env, check=True)
    subprocess.run([binary, "snapshot", "create"], cwd=editable, env=env, check=True)
    check(editable, "local", "reconcile")
    for key in ("1", "2"):
        history = subprocess.check_output([binary, "history", "Listing", key], cwd=editable, env=env)
        assert json.loads(history)[-1]["decision"] == "accept"
    shutil.rmtree(editable)
    subprocess.run([binary, "init"], cwd=project, env={"PATH": os.environ["PATH"]}, check=True)
    check(project, "local")
    check(project, "local", ONTO_MAX_RESULT_ROWS="1")
    (project / "ontology.yaml").write_text("""objects:
  Item:
    key: id
    source: items.json
    properties: {id: {}, amount: {}, label: {}, parent: {}}
    links: {next: {to: Item, via: parent}, other: {to: Item, via: parent}}
purposes:
  items: {reads: [Item.*]}
  masked: {reads: [Item.label]}
  empty: {reads: []}
actions: {}
""")
    with (project / "items.json").open("w") as f:
        for i in range(1, 24):
            label = {1: "", 2: None, 23: "Café '%_\\<script>"}.get(i, "ordinary")
            print(json.dumps(dict(id=2**53 + i, parent=2**53 + 1, amount=i // 2, label=label)), file=f)
    for purpose in ("items", "masked", "empty"):
        check(project, purpose)
    config = project / "ontology.yaml"
    config.write_text(config.read_text().replace("id: {}", "id: {tags: [identifier]}").replace("items:", "protected:"))
    check(project, "protected")
    listings = project / "listings"
    shutil.copytree(ROOT / "examples/listings", listings, ignore=shutil.ignore_patterns(".onto"))
    check(listings, "listing-maintenance")
    subprocess.run([binary, "snapshot", "create"], cwd=listings, env=env, check=True)
    subprocess.run([binary, "act", "listing-maintenance", "CorrectPrice", "1", '{"price":125000}', "impact"],
                   cwd=listings, env=env, check=True)
    check(listings, "listing-maintenance", "impact")
    check(listings, "listing-maintenance", "impact-limit", ONTO_MAX_RESULT_ROWS="1")
    check(listings, "agent-outreach")
    audit = subprocess.run([binary, "audit"], cwd=listings, env=env, capture_output=True, text=True, check=True).stdout
    assert [e["justification"] for e in json.loads(audit)].count("contact") == 1
