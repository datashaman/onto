# Publish a PostgreSQL dashboard

Use a materialized object when a dashboard repeats the same expensive
grouping. Onto reads a reviewed PostgreSQL view once per tenant and month,
then publishes only changed groups. Interactive requests query the smaller
table through the usual shared MCP permissions.

## Try the isolated example

From the repository root, with PostgreSQL tools, OpenSSL and Python 3.11+
on PATH, run as an unprivileged user on an isolated development machine.

```sh
cargo build --locked
ONTO_DIR=examples/aggregates target/debug/onto test
python3 -B tests/aggregates.py target/debug/onto
```

The [fixture](../../tests/aggregates.py) starts a temporary cluster with
local trust and a mock issuer. It limits coverage to October and November
2026 and compares the [MCP query](dashboard.sql) with the operator's
[raw query](reference.sql). For north, brand 11 and RSS, both feeds ran
in November. Only one ran during November 15–30, with seven runs and six
successes. The south tenant has an overlapping feed ID and separate totals.

Use the first day of the end month minus twelve months through the selected
end date for the monthly chart. Apply the selected start date only to
run totals. One start represents a feed's first active day in a calendar
month, using UTC business dates and one feed mapping per tenant. For exact
distinct counts within arbitrary ranges, use an authorized raw query or
report the metric unavailable. Never add distinct brand counts. Keep feed
status separate. Intersect requested brands with permitted brands in the
application. An empty intersection must return no rows. A dashboard filter
is not an access control. Grant this object only to principals allowed the
whole tenant summary for the selected columns.

## Provision and publish

1. Start with the [shared service](../../docs/shared-service.md). Adapt
   [setup.sql](setup.sql) in a disposable source database with an existing
   reader role. Review the view and constraints in a database migration.
   Use a dedicated target per dataset and definition. Only the operator
   publisher needs temporary tables, SELECT on the input and the listed
   writes. Keep the application tables and the edit store separate.
2. Adapt [ontology.yaml](ontology.yaml) to your issuer and assignments.
   Configure `DATABASE_URL` for the separate shared edit database,
   `CRM_DATABASE_URL` for the reader and `CRM_REFRESH_DATABASE_URL` for
   the publisher on the same CRM endpoint and database. Use verified TLS
   for TCP. Inject the publisher secret only into trusted refresh jobs.
   Keep it out of the MCP server. No actions or subject filters are allowed
   on this summary.
3. Register each required tenant and month in `daily_publications` before
   publishing. Each row represents one required calendar month, including
   months with no activity. The example registers thirteen months per
   tenant. Run in the configured project directory.

```sh
set -e
for tenant in north south; do
  for month in 2025-11 2025-12 2026-01 2026-02 2026-03 2026-04 2026-05 2026-06 2026-07 2026-08 2026-09 2026-10 2026-11; do
    onto refresh daily --tenant "$tenant" --month "$month"
  done
done
onto status --json --check
```

The target name is limited to 50 bytes to leave space for `_publications`.
Declare the generated identity key, date, dimensions and measures as
properties. Keep the tenant key private. Match input and target column
types and collations. The unique constraint follows tenant, date and
dimensions in declaration order. Review grants on summary fields separately
from raw data. Test policies and compare both queries before cutover.

## Check metrics before committing

On a fresh target, apply [metric-reference.sql](metric-reference.sql) after
setup and add this line under `objects.daily.materialize` before backfill.

```yaml
metric_reference: reporting.daily_reference
```

The input ranks runs. The reference checks for an earlier run in the same
month. Both must produce exactly two starts for the north RSS group on
November 2 and zero on November 20. Review the reference independently.
Onto checks that it names a distinct view. It cannot establish that the
two calculations are independent. Grant SELECT only to the publisher.
The reader needs schema usage to resolve both view names.

Return one row per tenant, date and dimension combination with matching
column names, types and deterministic collations. Include every declared
metric as a non-null finite integer or numeric value. Other measures
(such as total runs here) are outside the check. Missing, extra, duplicate
or unequal groups fail. Two empty slices agree.

Run the normal refresh command. Look for `metrics=pass`. The publisher
checks the complete proposed tenant-month against the reference in the
same repeatable-read snapshot, even on idle or incremental runs. Budget
for this full comparison. Failure rolls back rows and outbox consumption.
Inspect the inputs, fix the discrepancy and retry. Use `query_fresh` for
dashboards that must reject a recorded failure.

The ledger's revision and coverage timestamp record which definitions
passed and when. No local test result is reused. Later source changes are
checked on the next refresh. Adding, changing or removing the gate,
changing a declared metric or replacing either view definition requires
the fresh-target migration below.

## Limit work before ranking

During publication, Onto sets PostgreSQL's transaction-local
`onto.refresh_month` to the first day of the requested month (YYYY-MM-DD).
The example uses it before `row_number()` because each feed's ranking
starts over every month. Without the setting the view returns all months.
Onto still filters the view by tenant and date. The setting is a performance
hint and provides no access control.

Only apply this shortcut to calculations that need no earlier or later
months. Keep full history for rolling windows and lifetime counts. Check
`EXPLAIN (ANALYZE, BUFFERS)` on representative data. A date index or
partitioning may help if the source scan still dominates.

## Require fresh coverage in one read

A shared dashboard can call `query_fresh` with the following MCP arguments.
Use the [full dashboard SQL](dashboard.sql) for the chart. The simpler
query below counts runs for the selected dates.

```json
{
  "object": "daily",
  "from_month": "2025-11",
  "through_month": "2026-11",
  "sql": "SELECT sum(total_runs) AS runs FROM daily WHERE venture_id = 11 AND feed_channel = 'rss' AND day BETWEEN DATE '2026-11-15' AND DATE '2026-11-30'",
  "format": "json"
}
```

This returns seven runs for the north example. Declare every required
month, including months without activity. PostgreSQL checks the ledger
and reads the rows in one snapshot. Only the named summary and the
inclusive month range are available to SQL. Existing grants, masking,
identifier justification and result limits apply. Missing, incompatible,
failed, future-dated or expired coverage prevents a result, even for
`LIMIT 0`. Check MCP `isError`. If this tool is missing or fails, stop
or use an independently authorized source. Never silently retry through
`query`, which permits older results.

Each month has its own source snapshot. A successful read guarantees
coverage within `max_age`. Changes committed since the last check may
still be pending.

## Refresh changed brands only

Stay with monthly publication unless **every** source writer records
all affected brands and months transactionally. Use a fresh example
database, apply [setup.sql](setup.sql) and then
[incremental.sql](incremental.sql) before publishing. Add this block
under `objects.daily.materialize` in the example policy.

```yaml
incremental:
  dimension: venture_id
  outbox: reporting.daily_changes
```

Use one dedicated, logged, non-inherited table per summary. The selected
dimension must be a declared grouping column with the same type and
collation as its nullable outbox counterpart. Keep only the generated
ID unique so source writers never compete for one pending brand key.
Grant source writers INSERT only on the event columns, and grant the
publisher SELECT and DELETE. Never give the MCP service publisher
credentials. Onto installs no triggers. The sample view starts from feeds
and uses the runs primary key to rank days within each selected feed.

Enable tracking **before** backfill. Run the existing refresh loop for all
registered months. The first refresh builds the entire month. Here is a
single correction on the disposable fixture with a known, fixed mapping.

```sql
BEGIN;
UPDATE reporting.runs SET success_runs = 7
WHERE scope = 'north' AND feed_id = 1 AND day = DATE '2026-11-20';
INSERT INTO reporting.daily_changes (tenant, month, venture_id)
VALUES ('north', DATE '2026-11-01', 11);
COMMIT;
```

```sh
onto refresh daily --tenant north --month 2026-11
onto status --json --check
onto refresh daily --tenant north --month 2026-11 --full
```

An incremental refresh recomputes the entire affected brand-month,
including vanished groups. Record both sides of moves, old keys on deletes
and all affected historical months on mapping changes. Serialize conflicting
mapping and run changes, or append a null brand for every possibly affected
tenant-month to force full rebuilds. If tracking was bypassed, stop jobs,
restore tracking and reconcile **every** affected slice with `--full`
before relying on fresh coverage. An idle queue cannot detect missed writes.

Only captured event IDs are deleted in the publication transaction.
Rollback retains them. New or delayed commits remain for the next run.
The CLI reports mode, reason, events and distinct keys. A failed attempt,
full marker or change to all published brands forces a full retry.
A successful idle check advances coverage and preserves publication time.
Schedule periodic full checks, compare with the raw query and monitor
`pending.events`, `pending.oldest_age_seconds`, vacuum activity and disk
usage. A null `pending` means the operator could not inspect the queue.
Never expire pending work by age. Keep the previous monthly target
current until the new policy and backfill are verified.

To measure the cost locally, run the following on an isolated development
machine with space for 10 million synthetic records.

```sh
python3 -B tests/dashboard_benchmark.py target/debug/onto
```

The benchmark uses an unlogged synthetic runs table, four source writers
for non-idle cases and one or four authenticated readers. It compares
tracked refreshes with `--full` on the same view, then checks all rows
after draining and vacuuming. Timings include client startup. Use a
production-like staging database to assess durable write costs.

## Operate and recover

Schedule refreshes outside Onto. Set `max_age` to cover the slowest required
month. Reprocess both months after a date move, and all affected months
after a feed reassignment. Each month commits independently. Readers can
see different publication times across months. Never refresh from a
partially loaded upstream dataset. A successful empty view removes the
slice. The publisher serializes writes per target, waits up to five seconds
for locks and allows two minutes per statement. Retry the same command after
an interruption. Unchanged groups keep their IDs.

Use `describe` for diagnostics. Its `publication.registered` list includes
all registered months in the tenant. An empty `missing` list only confirms
those months have been published. Use `query_fresh` for a checked read.
A failed or stale refresh leaves the last complete result readable.
Check `onto status --check` before using it. Failed attempts can only be
recorded when the metadata store is writable. Monitor job exits separately.

The revision binds the object definition and PostgreSQL view text. Review
changes to underlying functions, tables and timezone conventions separately.
For a changed definition, provision a fresh target and publication table,
backfill all months, compare against the authorized raw query, then switch
the project with a reviewed policy reload. To roll back, stop the new job
and return to the previous authorized query and policy. Retain both tables
and their metadata for investigation. Never truncate the live table.
