"""Compare full and tracked publication under authenticated reads and source writes."""

import argparse
import json
from concurrent.futures import ThreadPoolExecutor
from tempfile import TemporaryDirectory
from threading import Event
from time import monotonic

from aggregate_benchmark import emit, metrics
from aggregates import cli, tracked_setup
import shared as h


def publish(full):
    return cli(
        "refresh",
        "daily",
        "--tenant",
        "north",
        "--month",
        "2026-11",
        *(["--full"] if full else []),
    )


def exercise(n, clients, changed, full, seconds):
    stop = Event()
    writes, reads, refreshes, lag = [], [], [], []
    query = "select sum(total_runs) as runs, sum(success_runs) as ok, sum(starts) as feeds from daily"
    sessions = [h.request("alice") for _ in range(clients)]
    base = int(h.sql("SELECT sum(total_runs) FROM reporting.daily"))

    def writer(i):
        # Each transaction updates disjoint feeds across the same set of brands.
        sql = f"""WITH affected AS (
            UPDATE reporting.runs SET total_runs=total_runs+5,success_runs=success_runs+3
            WHERE scope='north' AND day='2026-11-20' AND feed_id BETWEEN {100*i+1} AND {100*i+changed}
            RETURNING scope,feed_id)
            INSERT INTO reporting.daily_changes(tenant,month,venture_id)
            SELECT scope,'2026-11-01',feed_id%100 FROM affected"""
        while not stop.is_set():
            start = monotonic()
            assert h.sql(sql) == f"INSERT 0 {changed}"
            writes.append((monotonic() - start) * 1000)
            stop.wait(max(0, 0.1 - (monotonic() - start)))

    def reader(sid):
        last = base
        while not stop.is_set():
            before = len(writes)
            start = monotonic()
            result = h.call(
                "alice",
                sid,
                "query_fresh",
                object="daily",
                sql=query,
                from_month="2026-11",
                through_month="2026-11",
                format="json",
            )
            assert result.startswith("["), result
            (row,) = json.loads(result)
            reads.append((monotonic() - start) * 1000)
            runs = int(row["runs"])
            assert int(row["feeds"]) == n and runs >= last, row
            assert (runs - 300 * n) * 3 == (int(row["ok"]) - 240 * n) * 5, row
            if changed:
                count, remainder = divmod(runs - base, 5 * changed)
                assert remainder == 0
                lag.append(max(0, before - count))
            last = runs

    with ThreadPoolExecutor(4 + clients) as pool:
        start = monotonic()
        jobs = [pool.submit(reader, s) for s in sessions]
        if changed:
            jobs.extend(pool.submit(writer, i) for i in range(4))
        try:
            while len(refreshes) < 3 or monotonic() - start < seconds:
                for job in jobs:
                    if job.done():
                        job.result()
                if changed and not writes:
                    stop.wait(0.005)
                    continue
                t = monotonic()
                result = publish(full)
                if changed and "mode=checked" in result:
                    stop.wait(0.01)
                    continue
                refreshes.append((monotonic() - t) * 1000)
        finally:
            stop.set()
        for job in jobs:
            job.result()
        elapsed = monotonic() - start
    pending = int(h.sql("SELECT count(*) FROM reporting.daily_changes"))
    t = monotonic()
    publish(full)
    drain = monotonic() - t
    assert h.sql("SELECT count(*) FROM reporting.daily_changes") == "0"
    assert int(
        h.sql("SELECT sum(total_runs) FROM reporting.daily")
    ) == base + 5 * changed * len(writes)
    # Compare every published cell with the independent full month calculation.
    rows = "SELECT * FROM reporting.daily ORDER BY id"
    before = h.sql(rows)
    publish(True)
    assert h.sql(rows) == before
    h.sql("VACUUM reporting.daily_changes")
    emit(
        records=n * 100,
        clients=clients,
        brands=changed,
        full=full,
        refresh=metrics(refreshes),
        read=metrics(reads),
        write=metrics(writes),
        reads=len(reads),
        writes=len(writes),
        tx_per_second=len(writes) / elapsed,
        max_lag=max(lag, default=0),
        pending=pending,
        drain_seconds=drain,
        bytes_after_vacuum=int(
            h.sql("SELECT pg_total_relation_size('reporting.daily_changes')")
        ),
    )


def recovery():
    # Duplicate work for one brand stresses queue storage independently of source size.
    size = "SELECT pg_total_relation_size('reporting.daily_changes')"
    pending = "SELECT count(*) FROM reporting.daily_changes"
    insert = """INSERT INTO reporting.daily_changes(tenant,month,venture_id)
              SELECT 'north','2026-11-01',1 FROM generate_series(1,{count})"""
    stop = Event()

    def writer():
        while not stop.wait(0.025):
            h.sql(insert.format(count=100))

    for cycle in range(3):
        stop.clear()
        h.sql(insert.format(count=50000))
        peak = int(h.sql(size))
        with ThreadPoolExecutor(1) as pool:
            job = pool.submit(writer)
            start = monotonic()
            try:
                for _ in range(20):
                    publish(False)
                    if int(h.sql(pending)) < 5000:
                        break
                else:
                    raise AssertionError("backlog did not converge")
            finally:
                stop.set()
            job.result()
        caught_up = monotonic() - start
        publish(False)
        assert h.sql(pending) == "0"
        h.sql("VACUUM reporting.daily_changes")
        emit(
            cycle=cycle,
            backlog=50000,
            catch_up_seconds=caught_up,
            peak_bytes=peak,
            bytes_after_vacuum=int(h.sql(size)),
        )


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Assertions required")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--feeds", type=int, nargs="+", default=[10000, 100000])
    parser.add_argument("--seconds", type=float, default=3)
    args = parser.parse_args()
    with TemporaryDirectory(dir="/tmp") as tmp, h.fixture(args.binary, tmp):
        tracked_setup()
        for key in ("DATABASE_URL", "CRM_DATABASE_URL"):
            h.env[key] = h.env[key].split("?")[0] + "?host=" + tmp
        h.sql("ALTER TABLE reporting.runs SET UNLOGGED")
        for n in args.feeds:
            assert n >= 400 and n % 100 == 0
            h.sql(
                f"""TRUNCATE reporting.runs,reporting.feeds;
                INSERT INTO reporting.feeds SELECT 'north',i,i%100,'rss','internal' FROM generate_series(1,{n}) i;
                INSERT INTO reporting.runs SELECT 'north',i,date '2026-11-30'-d,10,8
                FROM generate_series(1,{n}) i CROSS JOIN generate_series(0,99) d;
                ANALYZE reporting.runs; ANALYZE reporting.feeds"""
            )
            publish(True)
            emit(
                index_bytes=int(h.sql("SELECT pg_indexes_size('reporting.runs')")),
                plan=h.sql(
                    """SET LOCAL onto.refresh_month='2026-11-01';
                 EXPLAIN (ANALYZE, BUFFERS, TIMING OFF) SELECT * FROM reporting.daily_input
                 WHERE scope COLLATE "C"='north' AND venture_id=ANY(ARRAY(SELECT 1))
                 AND day>='2026-11-01' AND day<'2026-12-01'"""
                ),
            )
            recovery()
            h.start()
            try:
                for clients in (1, 4):
                    for changed in (0, 1, 10, 100):
                        for full in (False, True):
                            exercise(n, clients, changed, full, args.seconds)
            finally:
                h.stop()
