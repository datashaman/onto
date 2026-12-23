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

## Operate and recover

Schedule refreshes outside Onto. Set `max_age` to cover the slowest required
month. Reprocess both months after a date move, and all affected months
after a feed reassignment. Each month commits independently. Readers can
see different publication times across months. Never refresh from a
partially loaded upstream dataset. A successful empty view removes the
slice. The publisher serializes writes per target, waits up to five seconds
for locks and allows two minutes per statement. Retry the same command after
an interruption. Unchanged groups keep their IDs.

Before querying, check that every required month appears in MCP
`describe` under `objects.daily.publication.registered` (sorted `YYYY-MM`
strings for the caller's tenant). Require `state` to be `fresh` for a
current dashboard. Treat absent metadata as unverified. An empty `missing`
list only confirms that registered months have been published. Onto cannot
infer intended coverage from arbitrary SQL. Missing or incompatible coverage blocks
reads. A failed or stale refresh leaves the last complete result readable.
Check `onto status --check` before using it. Failed attempts can only be
recorded when the metadata store is writable. Monitor job exits separately.

The revision binds the object definition and PostgreSQL view text. Review
changes to underlying functions, tables and timezone conventions separately.
For a changed definition, provision a fresh target and publication table,
backfill all months, compare against the authorized raw query, then switch
the project with a reviewed policy reload. To roll back, stop the new job
and return to the previous authorized query and policy. Retain both tables
and their metadata for investigation. Never truncate the live table.
