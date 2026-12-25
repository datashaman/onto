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
    assert "built" in build(**settings)
    assert read() == "O'Brien"
    assert query(f"SELECT count(*) FROM {table} WHERE label IS NULL AND amount IS NULL") == "1"
    assert "fresh" in build("--check", **settings)
    assert "fresh" in build(**settings)
    assert "built" in build("--full", **settings)
    changed = policy.replace("O''Brien", "changed")
    config.write_text(changed)
    assert "built" in build(**settings)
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


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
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
        h.sql("CREATE ROLE writer LOGIN; CREATE SCHEMA outputs AUTHORIZATION writer")
        exercise(binary, "postgres://shop/outputs/report", "outputs.report", h.sql,
                 SHOP_BUILD_DATABASE_URL=h.env["CRM_DATABASE_URL"].replace("reader@", "writer@"))
