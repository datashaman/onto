"""Benchmark a local Onto binary through an isolated HTTPS proxy and test issuer."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import platform
from statistics import median
import ssl
import subprocess
import sys
import tempfile
import time

import shared as s


def prepare(rows):
    s.sql(f"""TRUNCATE orders;
        INSERT INTO orders SELECT tenant, i, 7+i%10, i+offset_amount, owner
        FROM generate_series(1,{rows}) i CROSS JOIN
        (VALUES ('north',0,'alice'),('south',20000,'bob')) t(tenant,offset_amount,owner)""")
    Path("customers.csv").write_text(
        "tenant_id,id,name,email\n"
        + "".join(
            f"{tenant},{i},{tenant}{i},private{i}@example.org\n"
            for tenant in ("north", "south")
            for i in range(7, 17)
        )
    )
    policy = s.approval_policy().replace("Customer.name,", "Customer.name, Customer.email,")
    s.config.write_text(policy)
    s.proxy_tls = ssl.create_default_context(cafile="ca.crt")
    return hashlib.sha256(policy.replace(s.issuer, "https://localhost:PORT").encode()).hexdigest()


def table(sid, sql):
    text = s.call("alice", sid, "query", sql=sql)
    return [[v.strip() for v in line.split("|")[1:-1]] for line in text.splitlines() if line.startswith("|")][1:]


def exercise(report, smoke, mixed_seconds):
    sessions = []
    for _ in range(8):
        session, info = s.request("alice", full=True)
        report["server"] = info
        s.request("alice", session, "notifications/initialized", status=202)
        sessions.append(session)
    sid = sessions[0]
    original, v = s.read("alice", sid)
    assert original["amount"] == 42
    assert s.send("alice", sid, s.intent(v, 125))[0]["status"] == "recorded"
    order, version = s.read("alice", sid)
    assert order["amount"] == 125 and version != v and order["customer"] == {"id": "9", "name": "north9"}
    totals = Counter()
    for i in range(1, report["rows_per_tenant"] + 1):
        totals[7 + i % 10] += 125 if i == 42 else i
    expected = [[str(k), str(v)] for k, v in sorted(totals.items())]
    proposals = []

    def get(session):
        assert s.read("alice", session) == (order, version)

    def ordered(session):
        rows = table(
            session,
            'SELECT o.id, o.amount, c.email FROM "order" o JOIN customer c ON o.customer_id=cast(c.id as int) ORDER BY o.id LIMIT 50',
        )
        assert rows == [[str(i), str(125 if i == 42 else i), ""] for i in range(1, 51)]

    def aggregate(session):
        assert table(session, "SELECT customer_id,total FROM totals ORDER BY customer_id") == expected

    def reviewed(session):
        args = s.intent(version, 60000)
        preview = s.send(
            "alice", session, {k: v for k, v in args.items() if k != "idempotency_key"}, "preview_CorrectAmount"
        )[0]
        assert preview["requires_approval"] and preview["before"] == {"amount": 125}
        data = s.send("alice", session, args)[0]
        assert data["status"] == "pending"
        proposals.append(data["approval_id"])

    for operation in (get, ordered, aggregate, reviewed):
        for concurrency in (1, 8):

            def timed(i):
                start = time.perf_counter()
                try:
                    operation(sessions[i % concurrency])
                except Exception as error:
                    return type(error).__name__
                return (time.perf_counter() - start) * 1000

            with ThreadPoolExecutor(concurrency) as pool:
                for _ in range(1 if smoke else 20):
                    operation(sid)
                for run in range(1 if smoke else 3):
                    start = time.perf_counter()
                    samples = list(pool.map(timed, range(concurrency if smoke else 200)))
                    elapsed = time.perf_counter() - start
                    times = sorted(t for t in samples if isinstance(t, float))
                    errors = Counter(t for t in samples if isinstance(t, str))
                    percentiles = {
                        f"p{p}_ms": times[math.ceil(len(times) * p / 100) - 1] if times else None
                        for p in (50, 95, 99)
                    }
                    report["runs"].append(
                        dict(
                            workload=operation.__name__,
                            concurrency=concurrency,
                            run=run + 1,
                            samples_ms=samples,
                            errors=errors,
                            success_per_second=len(times) / elapsed,
                            **percentiles,
                        )
                    )
    if mixed_seconds:
        start = time.monotonic()
        batches = 0
        with ThreadPoolExecutor(8) as pool:
            while time.monotonic() - start < mixed_seconds:
                jobs = [pool.submit(op, session) for op, session in
                        zip((get, ordered, aggregate, reviewed) * 2, sessions)]
                for job in jobs:
                    job.result()
                batches += 1
        report["mixed"] = dict(seconds=time.monotonic() - start, operations=batches * 8)
    assert len(set(proposals)) == len(proposals) == int(s.sql("SELECT count(*) FROM onto_approvals", "log"))
    assert s.sql("SELECT count(*) FROM onto_edits", "log") == "1"
    get(sid)


def compare(before, after):
    """Reject incomparable runs before applying the release thresholds."""
    for field in ("platform", "cpu", "postgres", "seed", "normalized_policy_sha256", "budgets"):
        if not before.get(field) or before[field] != after.get(field):
            raise ValueError(f"missing or mismatched {field}")
    expected = {(op, n, i) for op in ("get", "ordered", "aggregate", "reviewed")
                for n in (1, 8) for i in range(1, 4)}

    def index(report):
        if report["smoke"] or report["rows_per_tenant"] != 10000 or not report["binary_sha256"]:
            raise ValueError("expected a full release report")
        if report["platform"].startswith("Linux") and not report.get("peak_rss_kib", 0) > 0:
            raise ValueError("missing Linux peak memory")
        rows = {}
        for row in report["runs"]:
            key = row["workload"], row["concurrency"], row["run"]
            samples = row["samples_ms"]
            rates = [row[k] for k in ("p50_ms", "p95_ms", "p99_ms", "success_per_second")]
            if (key in rows or row["errors"] != {} or len(samples) != 200
                    or not all(type(x) in (int, float) and math.isfinite(x) and x > 0 for x in samples + rates)
                    or rates[:3] != [sorted(samples)[i] for i in (99, 189, 197)]):
                raise ValueError(f"invalid measurement {key}")
            rows[key] = row
        if rows.keys() != expected:
            raise ValueError("expected three runs per workload at concurrency 1 and 8")
        return rows

    old, new = index(before), index(after)
    results = []
    for op, n in sorted({k[:2] for k in expected}):
        def med(rows, field):
            return median(rows[op, n, i][field] for i in range(1, 4))
        latency = med(new, "p95_ms") / med(old, "p95_ms")
        throughput = med(new, "success_per_second") / med(old, "success_per_second")
        results.append(dict(workload=op, concurrency=n, p95_ratio=latency, throughput_ratio=throughput,
                            investigate=latency > 1.20 or throughput < 0.85))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--smoke", action="store_true")
    parser.add_argument("--mixed-seconds", type=int, default=0)
    parser.add_argument("--compare", nargs=2, type=Path, metavar=("BASELINE", "CANDIDATE"))
    args = parser.parse_args()
    if args.compare:
        if args.binary or args.output or args.smoke or args.mixed_seconds:
            parser.error("use --compare alone")
        try:
            results = compare(*(json.loads(p.read_text()) for p in args.compare))
        except (ValueError, TypeError, KeyError, OSError, AttributeError, OverflowError) as error:
            parser.error(str(error))
        print(json.dumps(results, indent=2))
        return int(any(r["investigate"] for r in results))
    if not args.binary or not args.output or args.mixed_seconds < 0:
        parser.error("supply --binary, --output and a nonnegative duration")
    with args.binary.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    report = dict(
        smoke=args.smoke,
        rows_per_tenant=100 if args.smoke else 10000,
        seed="series-v1",
        platform=platform.platform(),
        cpu=platform.processor() or platform.machine(),
        invocation=sys.argv,
        postgres=subprocess.check_output(["postgres", "--version"], text=True).strip(),
        binary_sha256=digest,
        runs=[],
    )
    with tempfile.TemporaryDirectory() as tmp, s.fixture(args.binary, tmp):
        report["normalized_policy_sha256"] = prepare(report["rows_per_tenant"])
        try:
            report["budgets"] = {"ONTO_MAX_IN_FLIGHT": "8", "ONTO_QUERY_TIMEOUT_MS": "15000",
                                 "ONTO_QUERY_MEMORY_MIB": "256", "ONTO_MAX_RESULT_ROWS": "1000",
                                 "ONTO_MAX_RESULT_BYTES": "1048576"}
            s.env.update(report["budgets"])
            s.start()
            exercise(report, args.smoke, args.mixed_seconds)
            status = Path(f"/proc/{s.process.pid}/status")
            if status.exists():
                report["peak_rss_kib"] = int(status.read_text().split("VmHWM:")[1].split()[0])
        finally:
            s.stop()
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    assert len(report["runs"]) == (8 if args.smoke else 24)
    assert all(not run["errors"] and run["p50_ms"] <= run["p95_ms"] <= run["p99_ms"] for run in report["runs"]), (
        args.output
    )


if __name__ == "__main__":
    sys.exit(main())
