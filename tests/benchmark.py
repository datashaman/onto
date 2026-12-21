"""Benchmark a local Onto binary through an isolated HTTPS proxy and test issuer."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import platform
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


def exercise(report, smoke):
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
    assert len(set(proposals)) == len(proposals) == int(s.sql("SELECT count(*) FROM onto_approvals", "log"))
    assert s.sql("SELECT count(*) FROM onto_edits", "log") == "1"
    get(sid)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--smoke", action="store_true")
    args = parser.parse_args()
    with args.binary.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    report = dict(
        smoke=args.smoke,
        rows_per_tenant=100 if args.smoke else 10000,
        seed="series-v1",
        platform=platform.platform(),
        cpu=platform.processor(),
        invocation=sys.argv,
        postgres=subprocess.check_output(["postgres", "--version"], text=True).strip(),
        binary_sha256=digest,
        runs=[],
    )
    with tempfile.TemporaryDirectory() as tmp, s.fixture(args.binary, tmp):
        report["normalized_policy_sha256"] = prepare(report["rows_per_tenant"])
        try:
            s.start()
            exercise(report, args.smoke)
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
    main()
