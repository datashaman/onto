"""Private PostgreSQL publisher and authenticated dashboard reads."""

import json
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

import shared as h

EXAMPLE = h.ROOT / "examples/aggregates"


def setup():
    h.config.write_text(
        (EXAMPLE / "ontology.yaml")
        .read_text()
        .replace("https://identity.example.com", h.issuer)
    )
    h.sql((EXAMPLE / "setup.sql").read_text())
    h.sql("DELETE FROM reporting.daily_publications WHERE month < '2026-10-01'")


def cli(*args, code=0, **override):
    env = h.env | {
        "CRM_REFRESH_DATABASE_URL": h.env["CRM_DATABASE_URL"].replace(
            "reader@", "publisher@"
        )
    }
    p = subprocess.run(
        [h.BIN, *args], env=env | override, capture_output=True, text=True, timeout=140
    )
    assert p.returncode == code, (args, p.stdout, p.stderr)
    return p.stdout


def refresh(tenant="north", month="2026-11", **opts):
    return cli("refresh", "daily", "--tenant", tenant, "--month", month, **opts)


def test():
    setup()
    # Standalone reads cover both months. A publisher must scope its input before ranking.
    assert h.sql("SELECT count(*) FROM reporting.daily_input") == "5"
    assert (
        h.sql(
            """SET LOCAL onto.refresh_month='2026-10-01';
                 SELECT array_agg(day) FROM reporting.daily_input"""
        ).splitlines()[-1]
        == "{2026-10-31}"
    )
    h.sql(
        """ALTER TABLE reporting.daily ADD CHECK (
          current_setting('onto.refresh_month')::date = date_trunc('month', day::timestamp)::date)"""
    )
    policy = h.config.read_text()
    for invalid in [
        policy.replace("tenant_key: scope", "tenant_key: scope\n    source_acl: readers"),
        policy.replace("grain: [day, venture_id,", "grain: [day,"),
        policy.replace("field: day,", "field: client_type,"),
        policy.replace("reporting.daily_input", "reporting.daily_input;DROP"),
        policy.replace("dimensions: [venture_id", "dimensions: [day"),
        policy.replace(
            "actions: {}",
            "actions: {Bad: {on: daily, set: [starts], purposes: [dashboard]}}",
        ),
        policy.replace(
            "dashboard: {reads:",
            "dashboard: {filters: {daily: {owner: subject}}, reads:",
        ),
    ]:
        h.config.write_text(invalid)
        refresh(code=1)
    h.config.write_text(policy)
    assert "unpublished" in cli("status", "--check", code=1)
    refresh(month="2026-13", code=1)
    refresh(tenant="absent", code=1)
    refresh(CRM_REFRESH_DATABASE_URL=h.env["DATABASE_URL"], code=1)
    for t in ("north", "south"):
        refresh(t, "2026-10")
        refresh(t)
    assert "rows=3 inserted=0 changed=0 removed=0" in refresh()
    assert "fresh" in cli("status", "--refresh", "--check")
    h.start()
    try:
        sid = h.request("alice")

        def query(sql):
            return h.call("alice", sid, "query", sql=sql)

        def state():
            return json.loads(h.call("alice", sid, "describe"))["objects"]["daily"][
                "publication"
            ]["state"]

        def fresh(
            sql="select count(*) as n from daily",
            start="2026-11",
            end="2026-11",
            status=200,
        ):
            return h.call(
                "alice",
                sid,
                "query_fresh",
                status,
                object="daily",
                sql=sql,
                from_month=start,
                through_month=end,
                format="json",
            )

        daily = json.loads(h.call("alice", sid, "describe"))["objects"]["daily"]
        assert daily["metrics"]["starts"]["time"]["field"] == "day"
        assert "metrics" not in json.loads(h.call("eve", h.request("eve"), "describe"))["objects"]["daily"]
        assert state() == "fresh"
        assert json.loads(fresh()) == [{"n": 3}]
        for user, expected in [("bob", 99), ("eve", None)]:
            response = h.call(
                user,
                h.request(user),
                "query_fresh",
                object="daily",
                from_month="2026-11",
                through_month="2026-11",
                format="json",
                sql="select sum(total_runs) as total from daily",
            )
            assert json.loads(response)[0].get("total") == expected, response
        assert json.loads(fresh(start="2026-10")) == [{"n": 4}]
        assert fresh(start="2026-09") == "incomplete coverage"
        for sql in [
            "select 1",
            "select * from daily where exists(select * from secret)",
        ]:
            fresh(sql, status="denied")
        fresh(start="2026-12", status="denied")
        fresh(start="2026-00", status="denied")
        h.sql(
            "UPDATE reporting.daily_publications SET covered_at=now()+interval '1 day' WHERE month='2026-10-01'"
        )
        assert fresh(start="2026-10") == "stale coverage"
        assert json.loads(fresh()) == [{"n": 3}]
        refresh(month="2026-10")
        refresh("south", "2026-10")
        raw = h.sql((EXAMPLE / "reference.sql").read_text())
        assert raw == "2026-10-01|internal|1|1|0|0\n2026-11-01|internal|2|1|7|6", raw
        table = query((EXAMPLE / "dashboard.sql").read_text())
        assert all(row in table.replace(" ", "") for row in raw.splitlines()), table
        assert "99" in h.call(
            "bob", h.request("bob"), "query", sql="select total_runs from daily"
        )
        assert "99" not in query("select total_runs from daily")
        assert "0" in query(
            "select count(*) as n from daily where venture_id in (11) and feed_channel='api'"
        )
        assert "0" == h.call(
            "eve",
            h.request("eve"),
            "query",
            sql="select count(total_runs) as n from daily",
        ).splitlines()[3].strip("| ")
        assert "total_runs" not in h.call("eve", h.request("eve"), "describe")
        ids = "select id from reporting.daily order by id"
        before = h.sql(ids)
        h.sql(
            """ALTER TABLE reporting.daily ADD CONSTRAINT valid_total CHECK(total_runs>0);
              UPDATE reporting.runs SET total_runs=-1 WHERE scope='north' AND day='2026-11-20'"""
        )
        refresh(code=1)
        assert "7" in query("select total_runs from daily where day=date '2026-11-20'")
        h.sql("REVOKE SELECT ON reporting.daily_input FROM publisher")
        refresh(code=1)
        assert before == h.sql(ids) and state() == "failed"
        h.sql("GRANT SELECT ON reporting.daily_input TO publisher")
        h.sql(
            "UPDATE reporting.runs SET total_runs=12 WHERE scope='north' AND day='2026-11-20'"
        )
        with ThreadPoolExecutor(2) as pool:
            results = list(pool.map(lambda _: refresh(), range(2)))
        assert sum("changed=1" in r for r in results) == 1 and before == h.sql(ids)
        h.sql("INSERT INTO reporting.runs VALUES ('north',1,'2026-11-01',1,1)")
        assert "inserted=1 changed=1" in refresh()
        assert h.sql("SELECT starts FROM reporting.daily WHERE day='2026-11-02'") == "1"
        h.sql("DELETE FROM reporting.runs WHERE scope='north' AND day='2026-11-01'")
        assert "changed=1 removed=1" in refresh()
        h.sql("DELETE FROM reporting.runs WHERE scope='north' AND day='2026-11-02'")
        assert "changed=1 removed=1" in refresh()
        h.sql(
            "UPDATE reporting.daily_publications SET covered_at=now()-interval '3 hours' WHERE tenant='north'"
        )
        assert state() == "stale"
        assert fresh("select * from daily limit 0") == "stale coverage"
        h.sql("DELETE FROM reporting.runs WHERE scope='north' AND day>='2026-11-01'")
        h.sql(
            """CREATE FUNCTION fail() RETURNS trigger LANGUAGE plpgsql AS $$
              BEGIN RAISE EXCEPTION 'failure'; END $$;
              CREATE TRIGGER fail BEFORE UPDATE OF published_at ON reporting.daily_publications
              FOR EACH ROW EXECUTE FUNCTION fail()"""
        )
        h.sql(
            """CREATE TRIGGER fail_delete AFTER DELETE ON reporting.daily
              FOR EACH ROW EXECUTE FUNCTION fail()"""
        )
        refresh(code=1)
        assert "12" in query("select total_runs from daily")
        h.sql("DROP TRIGGER fail_delete ON reporting.daily")
        # Pause the publisher after deletion but before committing the new ledger.
        with ThreadPoolExecutor(2) as pool:
            blocker = pool.submit(
                h.sql,
                """BEGIN; LOCK reporting.daily_publications IN SHARE MODE;
                SELECT pg_sleep(2); COMMIT""",
            )
            for _ in range(100):
                if (
                    h.sql(
                        """SELECT count(*) FROM pg_locks WHERE relation='reporting.daily_publications'::regclass
                          AND mode='ShareLock' AND granted"""
                    )
                    == "1"
                ):
                    break
            else:
                raise AssertionError("ledger lock not acquired")
            writer = pool.submit(refresh, code=1)
            h.wait_for_lock("crm")
            assert "12" in query("select total_runs from daily")
            blocker.result()
            writer.result()
        refresh(code=1)
        assert state() == "failed"
        assert fresh() == "failed publication"
        assert "12" in query("select total_runs from daily")
        h.sql("DROP TRIGGER fail ON reporting.daily_publications")
        assert "rows=0 inserted=0 changed=0 removed=2" in refresh()
        assert h.sql("SELECT count(*) FROM reporting.daily") == "2"
        h.sql(
            "INSERT INTO reporting.daily_publications(tenant,month) VALUES ('north','2026-12-01')"
        )
        assert state() == "unpublished"
        for user, session, expected in [
            ("alice", sid, ["2026-10", "2026-11", "2026-12"]),
            ("bob", h.request("bob"), ["2026-10", "2026-11"]),
        ]:
            publication = json.loads(h.call(user, session, "describe"))["objects"][
                "daily"
            ]["publication"]
            assert publication["registered"] == expected
            assert "months" not in publication
        h.call("alice", sid, "query", status="denied", sql="select * from daily")
        refresh(month="2026-12")
        assert json.loads(fresh(start="2026-12", end="2026-12")) == [{"n": 0}]
        refresh(month="2026-10")
        # Hold the rows while a reader verifies the ledger, then invalidate both together.
        with ThreadPoolExecutor(2) as pool:
            mutation = pool.submit(
                h.sql,
                """BEGIN; LOCK reporting.daily IN ACCESS EXCLUSIVE MODE;
                DELETE FROM reporting.daily WHERE scope='north';
                DELETE FROM reporting.daily_publications WHERE tenant='north' AND month='2026-11-01';
                SELECT pg_sleep(2); COMMIT""",
            )
            for _ in range(100):
                if (
                    h.sql(
                        """SELECT count(*) FROM pg_locks WHERE relation='reporting.daily'::regclass
                    AND mode='AccessExclusiveLock' AND granted"""
                    )
                    == "1"
                ):
                    break
            else:
                raise AssertionError("summary lock not acquired")
            read = pool.submit(
                fresh, "select count(*) as n from daily", "2026-10", "2026-12"
            )
            h.wait_for_lock("crm")
            mutation.result()
            assert json.loads(read.result()) == [{"n": 1}]
        assert fresh(start="2026-10", end="2026-12") == "incomplete coverage"
        assert json.loads(fresh(start="2026-12", end="2026-12")) == [{"n": 0}]
        h.sql(
            """CREATE OR REPLACE VIEW reporting.daily_input AS
              SELECT scope,day,venture_id,feed_channel,client_type,starts,total_runs,success_runs
              FROM reporting.daily WHERE false"""
        )
        assert state() == "incompatible"
        assert fresh() == "incomplete coverage"
        refresh(code=1)
        h.call("alice", sid, "query", status="denied", sql="select * from daily")
    finally:
        h.stop()


def metric_gate():
    setup()
    policy = h.config.read_text().replace(
        "max_age: 2h", "max_age: 2h\n      metric_reference: reporting.expected"
    )
    h.sql("""
        CREATE TABLE reporting.control AS SELECT scope,day,venture_id,feed_channel,client_type,starts
          FROM reporting.daily_input;
        CREATE VIEW reporting.expected AS SELECT * FROM reporting.control;
        GRANT SELECT ON reporting.expected TO publisher;
        UPDATE reporting.control SET starts=999 WHERE scope='south' OR day<'2026-11-01';
    """)
    for bad in ["reporting.daily_input", "reporting.expected;DROP", "reporting.daily"]:
        h.config.write_text(policy.replace("reporting.expected", bad))
        refresh(code=1)
    h.config.write_text(policy)
    old = h.config.with_name("ungated.yaml")
    old.write_text(policy.replace("      metric_reference: reporting.expected", ""))
    diff = cli("diff", "--from", str(old), "--check", "--json", code=1)
    assert "metric_reference" in diff and "reporting.expected" not in diff
    old.write_text(policy)
    for field, replacement, kind in [
        ("max_age: 2h", "max_age: 48h", "publication_max_age"),
        ("reporting.daily_input", "reporting.other", "publication_input"),
        ("dimensions: [venture_id, feed_channel", "dimensions: [feed_channel, venture_id", "publication_grain"),
        ("max_age: 2h", "max_age: 2h\n      incremental: {dimension: venture_id, outbox: reporting.changes}",
         "publication_incremental"),
        (policy[policy.index("    materialize:"):policy.index("purposes:")], "", "materialize"),
    ]:
        h.config.write_text(policy.replace(field, replacement))
        diff = cli("diff", "--from", str(old), "--check", "--json", code=1)
        assert kind in diff and "reporting." not in diff, diff
    h.config.write_text(policy.replace("max_age: 2h", "max_age: 120m"))
    cli("diff", "--from", str(old), "--check")
    h.config.write_text(policy)
    assert "metrics=pass" in refresh()
    ledger = " FROM reporting.daily_publications WHERE tenant='north' AND month='2026-11-01'"
    stamp = h.sql("SELECT covered_at, published_at, revision" + ledger)
    for change in [
        "UPDATE reporting.control SET starts=NULL",
        "DELETE FROM reporting.control",
        "INSERT INTO reporting.control SELECT * FROM reporting.control",
        "UPDATE reporting.control SET starts=starts+1",
    ]:
        h.sql(change)
        refresh(code=1)
        assert h.sql("SELECT failed" + ledger) == "t"
        assert h.sql("SELECT covered_at, published_at, revision" + ledger) == stamp
        h.sql("TRUNCATE reporting.control; INSERT INTO reporting.control SELECT scope,day,venture_id,feed_channel,client_type,starts FROM reporting.daily_input")
    h.sql("DELETE FROM reporting.runs WHERE scope='north' AND day='2026-11-30'")
    refresh(code=1)
    assert h.sql("SELECT count(*) FROM reporting.daily") == "3"
    h.sql("DELETE FROM reporting.control WHERE scope='north' AND day='2026-11-30'")
    assert "removed=1" in refresh()
    assert h.sql("SELECT failed" + ledger) == "f"
    h.config.write_text(policy.replace("unit: feeds", "unit: accounts"))
    assert "incompatible" in cli("status", "--check", code=1)
    refresh(code=1)
    h.config.write_text(policy)
    h.sql("CREATE OR REPLACE VIEW reporting.expected AS SELECT * FROM reporting.control WHERE starts>=0")
    assert "incompatible" in cli("status", "--check", code=1)
    refresh(code=1)


def tracked_setup():
    setup()
    h.sql((EXAMPLE / "incremental.sql").read_text())
    h.config.write_text(
        h.config.read_text().replace(
            "max_age: 2h",
            "max_age: 2h\n      incremental: {dimension: venture_id, outbox: reporting.daily_changes}",
        )
    )


def gated_incremental():
    tracked_setup()
    h.sql((EXAMPLE / "metric-reference.sql").read_text())
    h.config.write_text(h.config.read_text().replace(
        "max_age: 2h", "max_age: 2h\n      metric_reference: reporting.daily_reference"
    ))
    view = (EXAMPLE / "incremental.sql").read_text().split("CREATE OR REPLACE VIEW")[1]
    h.sql("CREATE OR REPLACE VIEW" + view.replace("= 1 AS first_day", ">= 1 AS first_day"))
    refresh(code=1)
    assert h.sql("SELECT count(*) FROM reporting.daily") == "0"
    h.sql("CREATE OR REPLACE VIEW" + view)
    assert "metrics=pass" in refresh()
    assert "mode=checked" in refresh()
    # A missed change for brand 12 must fail even when only brand 11 is queued.
    h.sql("INSERT INTO reporting.runs VALUES ('north',3,'2026-11-01',1,1)")
    refresh(code=1)
    h.start()
    try:
        sid = h.request("alice")
        def fresh():
            return h.call("alice", sid, "query_fresh", object="daily", format="json",
                          sql="SELECT sum(starts) AS n FROM daily",
                          from_month="2026-11", through_month="2026-11")
        assert fresh() == "failed publication"
        assert "reason=retry" in refresh()
        assert json.loads(fresh()) == [{"n": 3}]
        h.sql("""DELETE FROM reporting.runs WHERE scope='north' AND day='2026-11-01';
                 INSERT INTO reporting.daily_changes(tenant,month,venture_id)
                 VALUES ('north','2026-11-01',11)""")
        refresh(code=1)
        assert fresh() == "failed publication"
        assert h.sql("SELECT count(*) FROM reporting.daily_changes") == "1"
        assert "reason=retry" in refresh()
        assert h.sql("SELECT count(*) FROM reporting.daily_changes") == "0"
        assert json.loads(fresh()) == [{"n": 3}]
    finally:
        h.stop()


def incremental():
    tracked_setup()
    ledger = (
        " FROM reporting.daily_publications WHERE tenant='north' AND month='2026-11-01'"
    )
    events = "INSERT INTO reporting.daily_changes(tenant,month,venture_id) VALUES "
    mark = events + "('north','2026-11-01',11)"
    assert "reason=initial" in refresh()
    refresh(month="2026-10")
    stamp = h.sql("SELECT published_at" + ledger)
    assert "mode=checked" in refresh()
    assert h.sql("SELECT published_at" + ledger) == stamp
    ids = "SELECT id FROM reporting.daily WHERE venture_id=12"
    before = h.sql(ids)

    def parity():
        source = "SELECT * FROM reporting.daily_input WHERE scope='north'"
        target = """SELECT scope,day,venture_id,feed_channel,client_type,starts,total_runs,success_runs
                    FROM reporting.daily WHERE scope='north'"""
        assert (
            h.sql(
                f"({source} EXCEPT ALL {target}) UNION ALL ({target} EXCEPT ALL {source})"
            )
            == ""
        )
        assert h.sql("SELECT records" + ledger) == h.sql(
            "SELECT count(*) FROM reporting.daily WHERE scope='north' AND day>='2026-11-01'"
        )

    # Hold the ledger after staging. A delayed lower ID and a concurrent append must survive.
    h.sql(mark)
    with ThreadPoolExecutor(3) as pool:
        late = pool.submit(h.sql, f"BEGIN; {mark}; SELECT pg_sleep(2); COMMIT")
        for _ in range(100):
            if h.sql("SELECT last_value FROM reporting.daily_changes_id_seq") == "2":
                break
        else:
            raise AssertionError("late event did not start")
        h.sql(mark)
        blocker = pool.submit(
            h.sql,
            "BEGIN; LOCK reporting.daily_publications IN SHARE MODE; SELECT pg_sleep(2); COMMIT",
        )
        for _ in range(100):
            if (
                h.sql(
                    "SELECT count(*) FROM pg_locks WHERE relation='reporting.daily_publications'::regclass AND mode='ShareLock' AND granted"
                )
                == "1"
            ):
                break
        else:
            raise AssertionError("ledger lock not acquired")
        writer = pool.submit(refresh)
        h.wait_for_lock("crm")
        h.sql(f"SET lock_timeout='250ms'; {mark}")
        late.result()
        blocker.result()
        assert "events=2 keys=1" in writer.result()
    assert (
        h.sql("SELECT array_agg(id ORDER BY id) FROM reporting.daily_changes")
        == "{2,4}"
    )
    report = json.loads(cli("status", "--json"))["objects"][0]
    assert report["pending"]["events"] == 2, report
    assert "events=2" in refresh()
    h.sql(
        f"""BEGIN; INSERT INTO reporting.runs VALUES('north',1,'2026-11-01',4,2);
          {mark}; {mark}; {events}('south','2026-11-01',11); COMMIT"""
    )
    assert "inserted=1 changed=1 removed=0 mode=incremental" in refresh()
    assert h.sql(ids) == before
    parity()
    h.sql(
        f"""BEGIN; DELETE FROM reporting.runs WHERE scope='north' AND day='2026-11-01';
          {mark}; COMMIT;
          CREATE FUNCTION fail_commit() RETURNS trigger LANGUAGE plpgsql AS $$
          BEGIN RAISE EXCEPTION 'stop'; END $$;
          CREATE TRIGGER stop BEFORE UPDATE OF published_at ON reporting.daily_publications
          FOR EACH ROW EXECUTE FUNCTION fail_commit()"""
    )
    refresh(code=1)
    assert h.sql("SELECT count(*) FROM reporting.daily_changes") == "2"
    assert h.sql("SELECT count(*) FROM reporting.daily WHERE day='2026-11-01'") == "1"
    h.sql("DROP TRIGGER stop ON reporting.daily_publications")
    assert "reason=retry" in refresh()
    parity()
    h.sql(
        f"""UPDATE reporting.feeds SET venture_id=13 WHERE scope='north' AND feed_id=1;
          {events}('north','2026-10-01',11),('north','2026-10-01',13),
                  ('north','2026-11-01',11),('north','2026-11-01',13)"""
    )
    assert "mode=incremental" in refresh()
    assert "reason=all" in refresh(month="2026-10")
    parity()
    h.sql(f"BEGIN; {mark}; ROLLBACK")
    assert "mode=checked" in refresh()
    h.sql(
        f"UPDATE reporting.runs SET day='2026-10-29' WHERE scope='north' AND feed_id=2; "
        f"{mark}; {events}('north','2026-10-01',11)"
    )
    refresh()
    refresh(month="2026-10")
    parity()
    h.sql(events + "('north','2026-11-01',NULL)")
    assert "reason=marker" in refresh()
    assert "reason=requested" in cli(
        "refresh", "daily", "--tenant", "north", "--month", "2026-11", "--full"
    )
    assert h.sql("SELECT tenant FROM reporting.daily_changes") == "south"
    h.sql("ALTER TABLE reporting.daily_changes ALTER COLUMN venture_id TYPE text")
    refresh(code=1)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, h.fixture(sys.argv[1], tmp):
        test()
    with tempfile.TemporaryDirectory() as tmp, h.fixture(sys.argv[1], tmp):
        metric_gate()
    with tempfile.TemporaryDirectory() as tmp, h.fixture(sys.argv[1], tmp):
        gated_incremental()
    with tempfile.TemporaryDirectory() as tmp, h.fixture(sys.argv[1], tmp):
        incremental()
        print("Aggregate checks passed")
