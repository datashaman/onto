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
    before = (root / "numbers.parquet").read_bytes()
    plan = run("build", "--plan")
    assert plan.index("Numbers: stale") < plan.index("Totals: stale")
    assert (root / "numbers.parquet").read_bytes() == before
    assert run("build", "--all").count(": built") == 2
    assert run("build", "--all", "--check").count(": fresh") == 2
    checks = root / "onto.transforms.yaml"
    checks.write_text("amounts: {purpose: review, assert: 'SELECT total = 18 FROM Totals'}")
    assert "amounts pass" in run("test", "transforms")
    checks.write_text("amounts: {purpose: review, assert: 'SELECT total = 17 FROM Totals'}")
    assert "amounts fail" in run("test", "transforms", ok=False)
    saved_targets = {p: p.read_bytes() for p in root.glob("*.parquet")}
    run("build", "--all", "--verify", ok=False)
    checks.unlink()
    metrics = root / "onto.metrics.yaml"
    metrics.write_text("total: {purpose: review, assert: 'SELECT total = 18 FROM Totals'}")
    sql.write_text("SELECT value AS id, value * 4 AS amount FROM range(1,4)")
    assert "total fail" in run("build", "Totals", "--verify", ok=False)
    metrics.unlink()
    assert all(p.read_bytes() == data for p, data in saved_targets.items())
    sql.write_text("SELECT 1 AS id, value AS amount FROM range(1,4)")
    assert "Numbers key fail" in run("test", "transforms", ok=False)

    assert "Numbers key fail" in run("build", "--all", "--verify", ok=False)
    assert all(p.read_bytes() == data for p, data in saved_targets.items())

    def saved():
        config.write_text("""objects:
  Result:
    source: numbers.parquet
    key: id
    properties: {id: {}, amount: {}}
purposes:
  review: {reads: [Result.*]}
""")
        return run("query", "review", "SELECT id, amount FROM Result ORDER BY id", "--format", "csv").splitlines()[1:]

    merge = policy.replace("target: numbers", "merge: true, target: numbers")
    config.write_text(merge)
    run("build", "Numbers", ok=False)
    sql.write_text("SELECT 2 AS id, 30 AS amount UNION ALL SELECT 4, 30")
    # The incoming batch sums to 60. Only the staged merge sums to 72.
    metrics.write_text("total: {purpose: review, assert: 'SELECT total = 72 FROM Totals'}")
    assert "total pass" in run("build", "--all", "--verify")
    metrics.unlink()
    assert saved() == ["1,3", "2,30", "3,9", "4,30"]
    config.write_text(merge.replace("merge: true", "replace_partitions: amount"))
    sql.write_text("SELECT 5 AS id, 30 AS amount")
    run("build", "Numbers")
    assert saved() == ["1,3", "3,9", "5,30"]
    config.write_text(merge)
    run("build", "Numbers", "--full")
    assert saved() == ["5,30"]
