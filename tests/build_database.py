"""Exercise the same operator contract against all database writers."""
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile


def exercise(binary, target, table, query, **settings):
    policy = """objects:
  Report:
    sql: SELECT 1 AS id, 'O''Brien' AS label, CAST(1.5 AS DOUBLE) AS amount UNION ALL SELECT 2, NULL, NULL
    key: id
    properties: {id: {}, label: {}, amount: {}}
    materialize: {target: 'TARGET'}
purposes:
  dashboard: {reads: [Report.*]}
""".replace("TARGET", target)
    env = {"PATH": os.environ["PATH"]}

    def build(*args, ok=True, **options):
        p = subprocess.run([binary, "build", "Report", *args], capture_output=True, timeout=30,
                           env=env | options, text=True)
        assert "secret17" not in p.stderr + p.stdout
        assert (p.returncode == 0) == ok, (args, p.stdout, p.stderr)
        return p.stdout

    def read():
        return query(f"SELECT label FROM {table} WHERE id=1")

    config = Path("ontology.yaml")
    config.write_text(policy)
    if settings:
        build(ok=False)
    assert "stale" in build("--check", ok=False, **settings)
    assert "verified" in build("--verify", **settings)
    assert read() == "O'Brien"
    assert query(f"SELECT count(*) FROM {table} WHERE label IS NULL AND amount IS NULL") == "1"
    assert "fresh" in build("--check", **settings)
    assert "fresh" in build(**settings)
    assert "built" in build("--full", **settings)
    merge = policy.replace("target:", "merge: true, target:").replace("SELECT 2, NULL, NULL", "SELECT 3, 'new', 1.5")
    config.write_text(merge)
    checks = Path("onto.metrics.yaml")
    # The incoming batch has two rows, but the final table retains a third.
    checks.write_text("count_rows: {purpose: dashboard, assert: 'SELECT count(*) = 2 FROM Report'}")
    assert "count_rows fail" in build("--verify", ok=False, **settings)
    assert query(f"SELECT count(*) FROM {table}") == "2"
    checks.write_text("count_rows: {purpose: dashboard, assert: 'SELECT count(*) = 3 FROM Report'}")
    assert "count_rows pass" in build("--verify", **settings)
    checks.unlink()
    assert query(f"SELECT count(*) FROM {table}") == "3"
    config.write_text(merge.replace("merge: true", "replace_partitions: id").replace("O''Brien","updated"))
    build("--verify", **settings)
    assert read() == "updated" and query(f"SELECT count(*) FROM {table}") == "3"
    downstream = merge.replace("purposes:", """  Summary:
    sql: SELECT count(*) AS id FROM Report
    key: id
    properties: {id: {}}
    materialize: {target: summary.parquet}
purposes:""")
    checks.write_text("summary: {purpose: dashboard, assert: 'SELECT id = 3 FROM Summary'}")
    config.write_text(downstream.replace("[Report.*]", "[Report.*, Summary.*]"))
    for flags in [[], ["--verify"]]:
        r = subprocess.run([binary, "build", "--all", *flags], capture_output=True, env=env | settings, timeout=30)
        assert not r.returncode, r.stderr
        Path("summary.parquet").unlink()
    checks.unlink()
    changed = policy.replace("O''Brien", "changed")
    config.write_text(changed)
    assert "verified" in build("--verify", **settings)
    assert read() == "changed"
    for invalid in [policy.replace("SELECT 2", "SELECT 1"), policy.replace("1 AS id", "'abc' AS id").replace("SELECT 2", "SELECT 'b'")]:
        config.write_text(invalid)
        build("--full", ok=False, **settings)
        assert read() == "changed"
    config.write_text(policy.replace("Report:", "Different:").replace("Report.*", "Different.*"))
    p = subprocess.run([binary, "build", "Different"], env=env | settings, capture_output=True, timeout=30)
    assert p.returncode and b"unrelated" in p.stderr
    config.write_text(policy)
    query(f"ALTER TABLE {table} ADD COLUMN extra TEXT")
    build("--full", ok=False, **settings)
    assert read() == "changed"


def group(binary, orders, totals, query, **settings):
    config = Path("ontology.yaml")
    policy = """objects:
  Orders:
    sql: SELECT 1 AS id, 10 AS amount
    key: id
    properties: {id: {}, amount: {}}
    materialize: {target: 'ORDERS_TARGET', merge: true}
  Totals:
    sql: SELECT 1 AS id, sum(amount) AS total FROM Orders
    key: id
    properties: {id: {}, total: {}}
    materialize: {target: 'TOTALS_TARGET', replace_partitions: id}
purposes:
  dashboard: {reads: [Totals.*]}
""".replace("ORDERS_TARGET", orders).replace("TOTALS_TARGET", totals)
    def verify(ok=True):
        p = subprocess.run([binary, "build", "--all", "--verify"], capture_output=True,
                           env={"PATH": os.environ["PATH"]} | settings, timeout=30)
        assert (p.returncode == 0) == ok, (p.stdout, p.stderr)
        return p

    def table(target):
        if target.startswith("sqlite:"):
            return target.split("#")[1]
        return ".".join(target.split("/")[-2:])

    left, right = table(orders), table(totals)

    def check(count, amount):
        assert query(f"SELECT count(*) FROM {left}") == str(count)
        assert query(f"SELECT sum(amount) FROM {left}") == str(amount)
        assert query(f"SELECT total FROM {right}") == str(amount)

    config.write_text(policy)
    verify()
    check(1, 10)
    config.write_text(policy.replace("1 AS id, 10", "2 AS id, 20"))
    checks = Path("onto.metrics.yaml")
    checks.write_text("combined: {purpose: dashboard, assert: 'SELECT total = 20 FROM Totals'}")
    assert b"combined fail" in verify(False).stdout
    check(1, 10)
    checks.write_text("combined: {purpose: dashboard, assert: 'SELECT total = 30 FROM Totals'}")
    verify()
    check(2, 30)
    checks.unlink()
    if orders.startswith("postgres:"):
        assert query(f"SELECT count(DISTINCT tx) FROM (SELECT xmin::text tx FROM {left} WHERE id=2 UNION ALL SELECT xmin::text FROM {right}) t") == "1"
        query(f"ALTER TABLE {right} ADD COLUMN extra TEXT")
        expected = b"schema changed"
    else:
        query(f"CREATE INDEX custom ON {right}(total)")
        expected = b"custom indexes"
    config.write_text(policy.replace("10 AS amount", "99 AS amount"))
    assert expected in verify(False).stderr
    check(2, 30)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        def grouped_query(sql):
            with sqlite3.connect("group.db") as db:
                row = db.execute(sql).fetchone()
                return str(row[0]) if row else ""
        group(binary, "sqlite://./group.db#orders", "sqlite://./group.db#totals", grouped_query)
        def query(sql):
            with sqlite3.connect("warehouse.db") as db:
                row = db.execute(sql).fetchone()
                return str(row[0]) if row else ""
        exercise(binary, "sqlite://./warehouse.db#report", "report", query)
        assert Path("warehouse.db").stat().st_mode & 0o077 == 0
        query("CREATE TABLE children (id BIGINT REFERENCES report(id) ON DELETE CASCADE)")
        query("INSERT INTO children VALUES (1)")
        query("ALTER TABLE report DROP COLUMN extra")
        failed = subprocess.run([binary, "build", "Report", "--full"], capture_output=True, env={"PATH": os.environ["PATH"]})
        assert failed.returncode and b"foreign keys" in failed.stderr, failed.stderr
        assert query("SELECT count(*) FROM children") == "1"
        os.chdir(binary.parent)
    import shared as h
    with tempfile.TemporaryDirectory() as tmp, h.fixture(binary, tmp):
        h.sql("CREATE ROLE writer LOGIN; CREATE SCHEMA outputs AUTHORIZATION writer; CREATE SCHEMA reports AUTHORIZATION writer")
        group(binary, "postgres://shop/outputs/group_orders", "postgres://SHOP/reports/group_totals", h.sql,
              SHOP_BUILD_DATABASE_URL=h.env["CRM_DATABASE_URL"].replace("reader@", "writer@"))
        exercise(binary, "postgres://shop/outputs/report", "outputs.report", h.sql,
                 SHOP_BUILD_DATABASE_URL=h.env["CRM_DATABASE_URL"].replace("reader@", "writer@"))
