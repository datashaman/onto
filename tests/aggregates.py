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
    assert h.sql("""SET LOCAL onto.refresh_month='2026-10-01';
                 SELECT array_agg(day) FROM reporting.daily_input""").splitlines()[-1] == "{2026-10-31}"
    h.sql("""ALTER TABLE reporting.daily ADD CHECK (
          current_setting('onto.refresh_month')::date = date_trunc('month', day::timestamp)::date)""")
    policy = h.config.read_text()
    for invalid in [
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

        assert state() == "fresh"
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
        h.sql("""ALTER TABLE reporting.daily ADD CONSTRAINT valid_total CHECK(total_runs>0);
              UPDATE reporting.runs SET total_runs=-1 WHERE scope='north' AND day='2026-11-20'""")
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
        h.sql("DELETE FROM reporting.runs WHERE scope='north' AND day>='2026-11-01'")
        h.sql("""CREATE FUNCTION fail() RETURNS trigger LANGUAGE plpgsql AS $$
              BEGIN RAISE EXCEPTION 'failure'; END $$;
              CREATE TRIGGER fail BEFORE UPDATE OF published_at ON reporting.daily_publications
              FOR EACH ROW EXECUTE FUNCTION fail()""")
        h.sql("""CREATE TRIGGER fail_delete AFTER DELETE ON reporting.daily
              FOR EACH ROW EXECUTE FUNCTION fail()""")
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
                    h.sql("""SELECT count(*) FROM pg_locks WHERE relation='reporting.daily_publications'::regclass
                          AND mode='ShareLock' AND granted""")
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
            publication = json.loads(h.call(user, session, "describe"))["objects"]["daily"]["publication"]
            assert publication["registered"] == expected
            assert "months" not in publication
        h.call("alice", sid, "query", status="denied", sql="select * from daily")
        refresh(month="2026-12")
        h.sql("""CREATE OR REPLACE VIEW reporting.daily_input AS
              SELECT scope,day,venture_id,feed_channel,client_type,starts,total_runs,success_runs
              FROM reporting.daily WHERE false""")
        assert state() == "incompatible"
        refresh(code=1)
        h.call("alice", sid, "query", status="denied", sql="select * from daily")
    finally:
        h.stop()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, h.fixture(sys.argv[1], tmp):
        test()
        print("Aggregate checks passed")
