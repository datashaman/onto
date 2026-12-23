"""Isolated deterministic dashboard comparison. Emit JSON lines, including plans."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
import platform
from statistics import median
import subprocess
import tempfile
import threading
from time import monotonic

from aggregates import EXAMPLE, refresh, setup
import shared as h


def emit(**data):
    print(json.dumps(data), flush=True)


def metrics(samples):
    return (
        dict(
            median_ms=median(samples),
            p95_ms=sorted(samples)[math.ceil(0.95 * len(samples)) - 1],
        )
        if samples
        else {}
    )


def measure(kind, sql, clients, expected, raw):
    sessions = [h.request("alice") if kind == "onto" else None for _ in range(clients)]
    gate = threading.Barrier(clients)
    samples, errors, peak = [], [], [0]
    done = threading.Event()

    def monitor():
        while not done.wait(0.05):
            rss = subprocess.run(
                ["ps", "-o", "rss=", "-p", str(h.process.pid)],
                capture_output=True,
                text=True,
            )
            peak[0] = max(peak[0], int(rss.stdout.strip() or 0))

    def query(sid):
        gate.wait(timeout=60)
        start = monotonic()
        if sid:
            table = h.call("alice", sid, "query", sql=sql)
            rows = [
                line.replace(" ", "").strip("|")
                for line in table.splitlines()
                if line.startswith("|")
            ][1:]
        else:
            rows = h.sql(sql).splitlines()
        elapsed = (monotonic() - start) * 1000
        if rows != expected:
            if sid and raw and not rows and clients == 4:
                errors.append(table[:120])
                return
            raise AssertionError((rows, expected))
        samples.append(elapsed)

    with ThreadPoolExecutor(clients + 1) as pool:
        watcher = pool.submit(monitor)
        start = monotonic()
        try:
            for _ in range(args.reads):
                list(pool.map(query, sessions))
        finally:
            done.set()
            watcher.result()
    emit(
        engine=kind,
        clients=clients,
        ok=len(samples),
        failures=len(errors),
        error=errors[:1],
        qps=len(samples) / (monotonic() - start),
        service_peak_kib=peak[0],
        **metrics(samples),
    )
    return median(samples) if samples else math.inf


def compare(n):
    h.sql(f"""TRUNCATE reporting.runs, reporting.feeds;
    INSERT INTO reporting.feeds SELECT 'north',i,i%100,'rss','internal' FROM generate_series(1,{n}) i;
    INSERT INTO reporting.runs SELECT 'north',i,'2026-11-30'::date-d,10,8
    FROM generate_series(0,99) d CROSS JOIN generate_series(1,{n}) i;
    ANALYZE reporting.runs; ANALYZE reporting.feeds;
    GRANT SELECT ON reporting.runs,reporting.feeds TO reader""")
    start = monotonic()
    for m in range(8, 12):
        refresh(month=f"2026-{m:02}")
    emit(records=n * 100, publish_seconds=monotonic() - start)
    expected = [
        f"2026-{m:02}-01|internal|{n}|100|{n * 160 if m == 11 else 0}|{n * 128 if m == 11 else 0}"
        for m in range(8, 12)
    ]
    policy = h.config.read_text()
    raw = (
        policy.split("objects:")[0]
        + """objects:
  feeds:
    source: postgres://crm/reporting/feeds
    tenant_key: scope
    key: feed_id
    properties: {feed_id: {}, venture_id: {}, client_type: {}, feed_channel: {}}
  runs:
    source: postgres://crm/reporting/runs
    tenant_key: scope
    key: id
    properties: {id: {}, feed_id: {}, day: {}, total_runs: {}, success_runs: {}}
purposes:
  dashboard: {reads: [feeds.*, runs.*]}
  limited: {reads: [runs.day]}
"""
    )
    times = {}
    for mode, config in (("summary", policy), ("raw", raw)):
        h.config.write_text(config)
        sql = (EXAMPLE / "dashboard.sql").read_text().split("\n", 1)[1].split(
            "  AND venture_id"
        )[0] + " GROUP BY 1,2 ORDER BY 1,2"
        if mode == "raw":
            sql = sql.replace("sum(starts)", "count(distinct r.feed_id)").replace(
                "FROM daily", "FROM runs r JOIN feeds f ON r.feed_id=f.feed_id"
            )
            pg = sql.replace(
                "runs r JOIN feeds f ON",
                "reporting.runs r JOIN reporting.feeds f ON r.scope=f.scope AND",
            ).replace("WHERE ", "WHERE r.scope='north' AND ")
        else:
            pg = sql.replace(
                "FROM daily\nWHERE", "FROM reporting.daily WHERE scope='north' AND"
            )
        emit(mode=mode, plan=json.loads(h.sql("EXPLAIN (FORMAT JSON) " + pg)))
        h.start()
        try:
            for clients in (1, 4):
                measure("postgres", pg, clients, expected, False)
                times[mode, clients] = measure(
                    "onto", sql, clients, expected, mode == "raw"
                )
        finally:
            h.stop()
    h.config.write_text(policy)
    for clients in (1, 4):
        if n >= 10000:
            assert times["summary", clients] < times["raw", clients]


def soak():
    # Hold computation constant so only the publication strategy varies.
    h.sql("""CREATE TABLE reporting.seed AS SELECT * FROM reporting.daily_input WHERE day>='2026-11-01';
    CREATE TABLE reporting.original AS TABLE reporting.seed;
    CREATE OR REPLACE VIEW reporting.daily_input AS SELECT * FROM reporting.seed;
    UPDATE reporting.daily_publications SET revision=NULL, published_at=NULL, covered_at=NULL;
    DELETE FROM reporting.daily_publications WHERE month<>'2026-11-01';
    DELETE FROM reporting.daily""")
    for strategy in ("replace", "changed"):
        h.sql("""TRUNCATE reporting.daily, reporting.seed;
              INSERT INTO reporting.seed SELECT * FROM reporting.original""")
        refresh()
        h.start()
        try:
            sid = h.request("alice")
            times, reads = [], []
            with ThreadPoolExecutor(1) as pool:
                for i in range(args.cycles):
                    limit = (0, 1, 100, 3000)[i % 4]
                    h.sql(f"""UPDATE reporting.seed SET total_runs=total_runs+1 WHERE ctid IN
                        (SELECT ctid FROM reporting.seed ORDER BY venture_id,day LIMIT {limit})""")
                    if i % 10 == 8:
                        h.sql("DELETE FROM reporting.seed WHERE venture_id=1")
                    if i % 10 == 9:
                        h.sql(
                            "INSERT INTO reporting.seed SELECT * FROM reporting.original WHERE venture_id=1"
                        )
                    before = h.sql("SELECT sum(total_runs) FROM reporting.daily")
                    after = h.sql("SELECT sum(total_runs) FROM reporting.seed")
                    start = monotonic()
                    if strategy == "changed":
                        job = pool.submit(refresh)
                    else:
                        job = pool.submit(
                            h.sql,
                            """BEGIN; LOCK TABLE reporting.daily IN SHARE ROW EXCLUSIVE MODE;
                        DELETE FROM reporting.daily WHERE scope='north' AND day>='2026-11-01' AND day<'2026-12-01';
                        INSERT INTO reporting.daily(scope,day,venture_id,feed_channel,client_type,starts,total_runs,success_runs)
                        SELECT * FROM reporting.seed; COMMIT""",
                        )
                    read = monotonic()
                    result = h.call(
                        "alice",
                        sid,
                        "query",
                        sql="select sum(total_runs) as n from daily",
                    )
                    reads.append((monotonic() - read) * 1000)
                    assert result.splitlines()[3].strip("| ") in (before, after), result
                    job.result()
                    times.append((monotonic() - start) * 1000)
                    assert h.sql("SELECT sum(total_runs) FROM reporting.daily") == after
                    if (i + 1) % 10 == 0:
                        emit(
                            strategy=strategy,
                            cycle=i + 1,
                            reads=metrics(reads),
                            cycle_ms=median(times),
                            stats=json.loads(
                                h.sql("""SELECT json_build_object('dead',n_dead_tup,'vacuum',vacuum_count,
                             'auto',autovacuum_count,'bytes',pg_table_size(relid),'index',pg_indexes_size(relid),
                             'waiting',(SELECT count(*) FROM pg_locks WHERE NOT granted))
                             FROM pg_stat_user_tables WHERE relid='reporting.daily'::regclass""")
                            ),
                        )
        finally:
            h.stop()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--feeds", type=int, nargs="+", default=[10000, 100000])
    parser.add_argument("--reads", type=int, default=10)
    parser.add_argument("--cycles", type=int, default=200)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp, h.fixture(args.binary, tmp):
        setup()
        h.env["ONTO_QUERY_MEMORY_MIB"] = "4096"
        h.sql("""ALTER TABLE reporting.runs SET UNLOGGED;
        ALTER TABLE reporting.runs ADD COLUMN id bigint GENERATED ALWAYS AS IDENTITY;
        INSERT INTO reporting.daily_publications(tenant,month) VALUES ('north','2026-08-01'),('north','2026-09-01')""")
        emit(
            platform=platform.platform(),
            cpu=os.cpu_count(),
            postgres=h.sql("SHOW server_version"),
            pool_mib=4096,
        )
        for size in args.feeds:
            compare(size)
        if args.cycles:
            soak()
