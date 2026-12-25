"""Build a dependency chain, then read the published file in a second project."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()
policy = """objects:
  Orders:
    source: orders.json
    key: id
    properties: {id: {}, cents: {}}
  Paid:
    sql: SELECT id, cents, 42 AS private FROM Orders WHERE cents > 0
    key: id
    properties: {id: {}, cents: {}}
    materialize: {target: output/paid.parquet}
  Totals:
    sql: WITH p AS (SELECT * FROM Paid) SELECT 1 AS id, sum(cents) AS total FROM p
    key: id
    properties: {id: {}, total: {}}
    materialize: {target: output/totals.parquet}
purposes:
  review: {reads: [Totals.*]}
"""


def run(*args, ok=True):
    p = subprocess.run([binary, *args], capture_output=True, text=True, timeout=30)
    assert (p.returncode == 0) == ok, (args, p.stdout, p.stderr)
    return p.stdout


with tempfile.TemporaryDirectory() as tmp:
    os.environ.pop("DATABASE_URL", None)
    os.environ["ONTO_DIR"] = tmp
    root = Path(tmp)
    config = root / "ontology.yaml"
    orders = root / "orders.json"
    orders.write_text('{"id":1,"cents":123}\n{"id":2,"cents":-1}\n')
    config.write_text(policy)
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert not (root / "output").exists()
    result = run("build", "Totals")
    assert result.index("Paid: built") < result.index("Totals: built")
    output = root / "output/totals.parquet"
    inode = output.stat().st_ino
    assert run("build", "Totals", "--check").count(": fresh") == 2
    assert run("build", "Totals").count(": fresh") == 2
    assert output.stat().st_ino == inode
    assert run("build", "Totals", "--full").count(": built") == 2
    config.write_text(policy.replace("sum(cents)", "sum(cents) + 1"))
    result = run("build", "Totals")
    assert "Paid: fresh" in result and "Totals: built" in result
    config.write_text(policy)
    orders.write_text('{"id":1,"cents":123}\n')
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert run("build", "Totals").count(": built") == 2
    original = output.read_bytes()
    assert original.startswith(b"PAR1") and output.stat().st_mode & 0o077 == 0
    config.write_text("""objects:
  Saved:
    source: output/totals.parquet
    key: id
    properties: {id: {}, total: {}}
purposes:
  review: {reads: [Saved.*]}
""")
    assert run("query", "review", "SELECT total FROM Saved", "--format", "csv").splitlines() == ["total", "123"]
    for invalid in [
        policy.replace("output/paid", "../paid"),
        policy.replace("output/paid", "output/totals"),
        policy.replace("FROM Orders", "FROM Totals"),
        policy.replace("sum(cents)", "sum(missing)"),
        policy.replace("sum(cents)", "sum(CAST('bad' AS BIGINT))"),
    ]:
        config.write_text(invalid)
        run("build", "Totals", ok=False)
        assert output.read_bytes() == original
    config.write_text(policy.replace("[Totals.*]", "[Totals.*, Orders.*]") + """
actions:
  Correct:
    on: Orders
    set: [cents]
    rules: ["cents > 0"]
    purposes: [review]
""")
    run("act", "review", "Correct", "1", '{"cents":456}', "invoice")
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert run("build", "Totals").count(": built") == 2
    assert run("build", "Totals", "--check").count(": fresh") == 2
    config.write_text(policy.replace("sum(cents)", "random()").replace("output/totals", "volatile"))
    assert "Totals: built" in run("build", "Totals")
    assert "Totals: stale" in run("build", "Totals", "--check", ok=False)
    config.write_text(policy)
    output.write_bytes(b"unrelated")
    run("build", "Totals", ok=False)
    assert output.read_bytes() == b"unrelated"
    output.unlink()
    output.symlink_to(orders)
    run("build", "Totals", ok=False)
    assert output.is_symlink()
