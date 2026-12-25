"""Exercise local metric checks using independent finance totals."""
import json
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
    actual = "SELECT id, 'USD', total FROM revenue UNION ALL SELECT 2, 'USD', 500"
    reference = "SELECT 2, 'USD', 500 UNION ALL SELECT id, 'USD', total FROM finance"
    def compare(left, right, ok=False):
        checks.write_text(f"daily:\n  purpose: review\n  actual: {left}\n  reference: {right}\n")
        assert ("daily pass" if ok else "daily fail") in run("test", "metrics", ok=ok)
    compare(actual, reference, True)
    compare(actual, reference.replace("500", "501"))
    assert "USD" not in run("test", "metrics", ok=False)
    detail = run("test", "metrics", "--details", ok=False)
    assert '"changed":1' in detail and "USD" in detail and "501" in detail, detail
    for bad in [reference.split(" UNION")[0], reference + " UNION ALL SELECT 3, 'USD', 1",
                reference + " UNION ALL SELECT 2, 'USD', 500", reference.replace("500", "501"),
                reference.replace("USD", "EUR"), reference.replace("500", "NULL")]:
        compare(actual, bad)
        compare(bad, actual)
    for bad in ["SELECT 1", "SELECT 1, 2 WHERE false", "SELECT NULL, 1", "SELECT 1, CAST(2.5 AS DOUBLE)",
                "SELECT 1, 2 UNION ALL SELECT 1, 2"]:
        compare(bad, bad)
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
    orders.write_text(original.replace("12500", "-2500"))
    run(*dashboard, ok=False)
    run("get", "dashboard", "revenue", "1", ok=False)
    assert "-2500" in run("query", "review", "SELECT total FROM revenue")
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

    # A new part in a linked source invalidates the parent observation too.
    Path("parts").mkdir()
    Path("parts/a").write_text('{"id":1,"total":12500}\n{"id":2,"total":0}\n')
    linked = gated.replace("source: finance.json", "source: parts/\n    format: json").replace(
        "    quality:", "    links: {ref: {via: id, to: finance}}\n    quality:").replace(
        "      rules:", "      rules:\n        linked: {link: ref, exists: true}")
    config.write_text(linked)
    run("status", "--refresh", "--check")
    assert "12500" in run(*dashboard)
    Path("parts/b").write_text('{"id":3,"total":0}\n')
    run(*dashboard, ok=False)
    run("status", "--refresh", "--check")
    assert "12500" in run(*dashboard)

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
    window = defined.replace("grain: []", "grain: [id]").replace(
        "kind: all_time", "kind: window, field: id, period: day, timezone: Africa/Johannesburg")
    config.write_text(window)
    run("policies")
    config.write_text(window.replace("Africa/Johannesburg", "Mars/Nowhere"))
    run("policies", ok=False)
    Path("old.yaml").write_text(defined)
    config.write_text(defined.replace("USD cents", "EUR cents"))
    change = run("diff", "--from", "old.yaml", "--check", "--json", ok=False)
    assert "revenue.total" in change and "EUR cents" not in change
    row, = json.loads(run("diff", "--from", "old.yaml", "--json", "--details"))["changes"]
    assert row["before"]["unit"] == "USD cents" and row["after"]["unit"] == "EUR cents"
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

    config.write_text(defined)
    assert '"revenue.total"' in run("metrics", "review")
    checks.write_text("singleton: {purpose: review, grain: revenue.total}\n")
    assert "singleton pass" in run("test", "metrics")
    config.write_text(defined.replace("1 AS id, sum(cents) AS total FROM orders WHERE paid",
                                      "id, cents AS total FROM orders"))
    assert "singleton fail" in run("test", "metrics", ok=False)

    grouped = defined.replace("1 AS id, sum(cents) AS total FROM orders WHERE paid",
                              "id, paid, cents AS total FROM orders").replace(
        "properties: {id: {}, total: {}}", "properties: {id: {}, paid: {}, total: {}}", 1
    ).replace("grain: []", "grain: [paid]") + "  restricted: {reads: [revenue.total]}\n"
    for hidden in [grouped.replace("revenue.*", "revenue.paid"),
                   grouped.replace("paid: {}, total:", "paid: {tags: [identifier]}, total:")]:
        config.write_text(hidden)
        assert run("metrics", "review").strip() == "{}"
    config.write_text(grouped)
    assert run("metrics", "restricted").strip() == "{}"
    checks.write_text("by_status: {purpose: restricted, grain: revenue.total}\n")
    run("test", "metrics", ok=False)
    checks.write_text("by_status: {purpose: review, grain: revenue.total}\n")
    assert "by_status pass" in run("test", "metrics")
    for value in ["true", "null"]:
        orders.write_text(original.replace("false", value))
        assert "by_status fail" in run("test", "metrics", ok=False)
