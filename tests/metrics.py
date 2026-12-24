"""Exercise local metric checks using independent finance totals."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()
ontology = """objects:
  orders:
    source: orders.json
    key: id
    properties: {id: {}, paid: {}, cents: {}}
  revenue:
    sql: SELECT 1 AS id, sum(cents) AS total FROM orders WHERE paid
    key: id
    properties: {id: {}, total: {}}
  finance:
    source: finance.json
    key: id
    properties: {id: {}, total: {}}
purposes:
  review: {reads: [revenue.*, finance.*]}
"""
suite = """positive:
  purpose: review
  assert: SELECT total > 0 FROM revenue
paid_total:
  purpose: review
  reconcile: SELECT r.total, f.total AS expected FROM revenue r CROSS JOIN finance f
"""


def run(*args, ok=True):
    p = subprocess.run([binary, *args], capture_output=True, text=True, timeout=30)
    assert p.returncode == (0 if ok else 1), (args, p.stdout, p.stderr)
    return p.stdout


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    for key in ["DATABASE_URL", "ONTO_DIR"]:
        os.environ.pop(key, None)
    config = Path("ontology.yaml")
    config.write_text(ontology)
    checks = Path("onto.metrics.yaml")
    checks.write_text(suite)
    Path("orders.json").write_text('{"id":1,"paid":true,"cents":12500}\n{"id":2,"paid":false,"cents":500}\n')
    Path("finance.json").write_text('{"id":1,"total":12500}\n')
    assert "paid_total pass" in run("test", "metrics")
    config.write_text(ontology.replace(" WHERE paid", ""))
    result = run("test", "metrics", ok=False)
    assert "positive pass" in result and "paid_total fail" in result and "13000" not in result
    config.write_text(ontology)
    for sql in ["SELECT NULL, NULL", "SELECT 1, 1 WHERE false", "SELECT 1, 1 UNION ALL SELECT 1, 1",
                "SELECT 1", "SELECT cents, cents FROM orders", "SELECT missing FROM finance"]:
        checks.write_text(f'bad: {{purpose: review, reconcile: "{sql}"}}')
        run("test", "metrics", ok=False)
    checks.write_text(suite + suite)
    run("test", "metrics", ok=False)

    gated = ontology.replace("  revenue:", """    quality:
      check_every: 1h
      rules:
        positive: {field: cents, min: 1}
  revenue:""") + "  dashboard: {reads: [revenue.*], require_quality: [orders]}\n"
    config.write_text(gated)
    dashboard = ["query", "dashboard", "SELECT total FROM revenue"]
    run(*dashboard, ok=False)
    run("status", "--refresh", "--check")
    assert "12500" in run(*dashboard)
    orders = Path("orders.json")
    original = orders.read_text()
    orders.write_text(original.replace(":500}", ":-5}"))
    run("status", "--refresh", "--check", ok=False)
    run(*dashboard, ok=False)
    run("get", "dashboard", "revenue", "1", ok=False)
    run("query", "review", "SELECT total FROM revenue")
    orders.write_text(original)
    run("status", "--refresh", "--check")
    assert "12500" in run(*dashboard)
    config.write_text(gated + "\n")
    run(*dashboard, ok=False)
    config.write_text(gated.replace("[orders]", "[finance]"))
    run("policies", ok=False)

    defined = ontology.replace("  finance:", """    metrics:
      total:
        owner: Finance
        unit: USD cents
        inclusion: Paid orders only
        rollup: none
        grain: []
        time: {kind: all_time}
  finance:""")
    config.write_text(defined)
    run("policies")
    Path("old.yaml").write_text(defined)
    config.write_text(defined.replace("USD cents", "EUR cents"))
    change = run("diff", "--from", "old.yaml", "--check", "--json", ok=False)
    assert "revenue.total" in change and "EUR cents" not in change
    for old, new in [
        ("owner: Finance", "owner: '  '"),
        ("owner: Finance", "owner: Finance\n        owner: Sales"),
        ("rollup: none", "rollup: average"),
        ("grain: []", "grain: [total]"),
        ("grain: []", "grain: [id, id]"),
        ("grain: []", "grain: [missing]"),
        ("kind: all_time", "kind: window, field: id, period: day, timezone: UTC"),
        ("      total:", "      absent:"),
    ]:
        config.write_text(defined.replace(old, new))
        run("policies", ok=False)
