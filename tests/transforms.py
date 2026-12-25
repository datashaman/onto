"""Local transform authoring, planning and publication."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()
policy = """objects:
  Numbers:
    sql_file: transforms/numbers.sql
    key: id
    properties: {id: {}, amount: {}}
    materialize: {target: numbers.parquet}
  Totals:
    sql: SELECT 1 AS id, sum(amount) AS total FROM Numbers
    key: id
    properties: {id: {}, total: {}}
    materialize: {target: totals.parquet}
purposes:
  review: {reads: [Numbers.*, Totals.*]}
"""


def run(*args, ok=True):
    r = subprocess.run([binary, *args], cwd=root, env={"PATH": os.environ["PATH"]},
                       text=True, capture_output=True, timeout=30)
    assert (r.returncode == 0) == ok, (args, r.stdout, r.stderr)
    return r.stdout


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    config = root / "ontology.yaml"
    config.write_text(policy)
    sql = root / "transforms/numbers.sql"
    sql.parent.mkdir()
    sql.write_text("SELECT value AS id, value * 2 AS amount FROM range(1,4)")
    assert "12" in run("query", "review", "SELECT * FROM Totals")
    assert run("build", "Totals").count(": built") == 2
    for args in [["init", "-q"], ["add", "ontology.yaml", "transforms"],
                 ["-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "base"]]:
        subprocess.run(["git", *args], cwd=root, check=True)
    sql.write_text("SELECT value AS id, value * 3 AS amount FROM range(1,4)")
    assert "sql" in run("diff", "HEAD", "--json")
    assert "stale" in run("build", "Totals", "--check", ok=False)
    config.write_text(policy.replace("transforms/", "../"))
    run("build", "Totals", ok=False)
    config.write_text(policy)
