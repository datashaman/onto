# Onto v1.1.0 — Materialized aggregates

**Draft for review · 23 December 2026**

An operator can publish a daily PostgreSQL summary for a dashboard while
people keep reading the last complete result. A user can filter by brand,
channel and date, get the same totals as the source query and tell when the
result was last refreshed.

## 1. Why this release

In the synthetic CDE Platform Dashboard trial an external summary reduced
10 million daily records to 10,000 rows. The median single-client Onto read
fell from 4.835 s to 16.3 ms. Four concurrent raw reads exhausted the 4 GiB
pool. All 40 summary reads completed at a median of 32.4 ms. These are
local observations on PostgreSQL 18.6 with mock OAuth. Production latency
and comparisons with Foundry remain unknown.

The trial also exposed two correctness failures. Truncating the live table
blocked reads and produced empty results. Overlapping monthly replacements
duplicated 3,000 rows and doubled totals. The release must reproduce both
failure scenarios safely on disposable data and prevent them.

## 2. Operator workflow

Use the existing [PostgreSQL source](../reference.md#sources) as the
published object. Add an optional declaration to that object. The following
fragment belongs in a [shared project](../shared-service.md) with a dataset,
issuer and tenant assignments. All additions in this spec are proposed.

```yaml
objects:
  daily:
    source: postgres://crm/reporting/daily
    key: id
    tenant_key: scope
    properties:
      id: {}
      day: {}
      venture_id: {}
      feed_channel: {}
      client_type: {}
      starts: {}
      total_runs: {}
      success_runs: {}
    materialize:
      input: reporting.daily_input
      date: day
      dimensions: [venture_id, feed_channel, client_type]
      max_age: 2h
purposes:
  dashboard:
    reads: [daily.*]
actions: {}
```

Ship a runnable example with synthetic sources, reviewed SQL for the input
view, target table, publication metadata, roles and grants, and a policy
test. Provision these once through normal database migrations. Onto manages
refreshes. The existing read service must never need DDL or write access.

```sh
onto refresh daily --tenant north --month 2026-11
onto status
onto status --refresh --check
```

The refresh command is operator-only. Require an explicit tenant and calendar
month. Validate both before connecting. Exit zero only after commit. Print
the tenant, object, month, published row count and inserted, changed and
removed counts. Use existing CLI error conventions. An external scheduler
can invoke the same command. Status checks never publish data.

Use a separate operator credential such as `CRM_REFRESH_DATABASE_URL` for
the same database. Grant SELECT on the reviewed input and only the required
target and metadata privileges. Keep it out of the server, agents, YAML,
logs and command arguments. Reject a different database, missing privileges,
unqualified or invalid identifiers, arbitrary SQL in configuration, and
incompatible schemas before mutation. Quote validated identifiers and bind
values. Never infer a writable target from an ordinary object.

## 3. What the numbers mean

The input view emits one row per tenant, business date and dimension tuple.
Use a PostgreSQL DATE with a documented business timezone at ingestion.
Validate non-null scope, date and dimensions, unique grain and compatible
measure types. The target adds a generated, stable single-column object key
and a unique constraint on scope, day and every dimension. Preserve IDs
when measures change. Never reuse a deleted ID for a different group.

For the CDE example, join runs to a single feed on **tenant and feed ID**.
Require a unique feed mapping. Use the same join and missing-feed semantics
as the raw reference query. Include only the following measures.

- Sum total and successful runs per day. Preserve integer precision and fail
  on overflow. Apply the requested date bounds to these sums.
- Count active brands with distinct venture IDs after filtering. Never add
  daily distinct counts.
- Mark one first activity per tenant, feed and calendar month before daily
  grouping. Sum these starts for monthly running feeds only when the range
  starts at the month boundary and each feed has one dimension tuple in
  that month. Count a feed again in a new month.

Provide a reference query and a dashboard query in the example. Preserve
the two windows used by CDE. Filter by tenant, permitted brands and channel
first. An empty permitted brand list yields no rows. Group by calendar
month and client type from the start of the end month minus twelve months
through the selected end date, inclusive. Apply the selected start date
only inside the run sums. Keep current feed status counts separate.

For a November 15–30 selection, a feed active only on November 2 counts
toward November running feeds and contributes zero selected runs. A feed
active on November 2 and 20 contributes one start on November 2. A query
for distinct feeds **within** November 15–30 must still count that feed once.
For that separate metric with partial starts,
changing dimension membership or distinct counts across months, use the
authorized exact source query or report that the metric is unavailable.
Never expose raw rows to a summary-only purpose. Label starts explicitly.
Do not rewrite arbitrary user SQL.

## 4. Atomic refresh and recovery

One publication covers one dataset, object, tenant and half-open calendar
month. Dedicate each target to one dataset and definition. In one transaction
on one connection, perform these steps.

1. Acquire a bounded `SHARE ROW EXCLUSIVE` lock on the target **before**
   reading the input. Serialize publishers across that table. Ordinary
   readers must continue. Fail cleanly on timeout or cancellation.
2. Stage the complete requested slice from one consistent source statement.
   Validate it before touching published rows. Reject duplicates and scope
   mismatches. A successful empty slice removes its previous groups. A
   missing relation, failed read or interrupted refresh must never do so.
3. Insert new groups, update only changed measures using null-safe comparison
   and delete vanished groups only inside the staged tenant and month.
   Do not truncate, drop, swap or rewrite unchanged target rows.
4. Commit the rows and successful publication metadata together. Roll back
   on any error. A lost reply can be retried with the same scope. Repeating
   unchanged input must report zero row changes and preserve keys.

By default recompute the whole source month and write only changes. A late earlier event can move a start between days. Reprocess
both months for a date correction that crosses a boundary, and every affected
month for changed feed mappings. Document the temporary difference between
separately committed months. Onto never installs source triggers.

A reader must observe either complete version of a slice, including during
a forced rollback. Read published rows and their corresponding metadata
from a consistent snapshot when returning them together. Test the actual
Onto read path, including multiple batches. Never substitute an empty success
for a storage or transport failure.

### Follow-up experiment outside v1.1.0

Ship full-month computation with change-aware writes first. Keep the
following optimization out of the v1.1.0 configuration and release gates.

In the synthetic trial, full-month change-aware writes cut row mutations
by about 95% over 40 refreshes at 1M rows, with a modest latency cost.
Recomputing only affected brands reduced the time for one changed group
including ingestion to about 40 ms at 1M rows and 867 ms at 10M rows.
The 10M run had one observation per change volume. Do not hard-code the
trial's 100-brand threshold. The extra (feed_id, date) index took
214.23 MiB and 2.62 seconds to build at 10M rows. Include this cost when
assessing a deployment.

For an opt-in prototype require a declared dimension, a reviewed input view
that can efficiently restrict that dimension and a dedicated change table
in the same database. The application or DBA owns tracking and indexes.
Grant the publisher SELECT and DELETE on that queue only in this mode.

- Record an immutable marker ID, tenant, month and brand transactionally
  with each source change. Cover both sides of moves and deletions.
  Changing a feed's brand, channel or client type must invalidate every
  affected historical month, including the former brand. A runs-only
  trigger missed a brand reassignment in the trial. If coverage cannot be
  guaranteed, use the default path.
- Under the publication lock, capture visible marker IDs and input rows
  from one consistent snapshot. Deduplicate the work by brand. Recompute
  each affected brand's entire month across all channels and client types.
  Restrict vanished-group deletion to those brands, even for empty input.
  Acknowledge only captured IDs in the publication transaction. Rollback
  retains the work. Never acknowledge by maximum sequence number since
  writers may commit out of order.
- Require a full build for initial publication, uncertain coverage, a
  changed definition or all brands affected. Support `--full` for repair
  and periodic reconciliation. Require complete coverage before resuming
  incremental operation. If a required input is unavailable, fail closed.
  An empty queue on a healthy initialized slice records a successful check
  without changing rows or claiming a new publication.
- Avoid holding a unique queue key for the duration of recomputation.
  A two-second transaction deleting a pending key delayed a concurrent
  write to that key by 1.6 seconds when started 400 ms later. Test source
  write latency as well as dashboard latency. In a separate PostgreSQL
  18.6 probe, acknowledging only visible IDs 1 and 3 left late-committing
  ID 2 and concurrent ID 4 pending. The same-brand insert completed within
  a 250 ms lock timeout. This checks queue behavior alone.
- Test against a fresh full result after every
  change. Include a concurrent same-brand write during publication, a
  late commit with a lower ID, feed reassignment, rollback and repair.
  Record ingestion p95, index size, queue growth and query plans. Verify
  that sparse runs avoid a full source scan and preserve unaffected IDs.

## 5. Permissions and freshness

Keep the [v1 contract](../reference.md#compatibility-for-v1). Use normal
purpose grants, private tenant predicates and identifier checks on reads.
A summary is a separate disclosure decision. Aggregation cannot reconstruct
a subject filter that was discarded. Reject unsupported subject-scoped
summaries and actions targeting a materialized object. Test overlapping keys
and differently authorized users. Leave Laravel authorization and business
writes in the application. Do not add an MCP refresh tool or result cache.

Record last successful publication time in UTC, input definition revision,
scope, row count and duration, including successful empty months. Keep the
last attempt and sanitized failure separately. A failed attempt must leave
the previous success intact. Detect a definition change and require a
reviewed rebuild before serving incompatible results.

Extend [status](source-freshness.md) to distinguish never published, fresh,
stale and failed refreshes. Expose last verified coverage separately from publication time.
Use the covered source snapshot time for freshness, including successful
full refreshes with unchanged results. Never infer freshness from business dates or a failed
attempt. In the follow-up, flag pending work separately. Report missing coverage for requested months. An
unpublished slice cannot stand for zero activity. Make expected coverage
explicit in the dashboard query or preflight. Show the oldest relevant
publication and any missing months. Retain the last complete result with a
visible warning on stale data. Keep `--check` nonzero for unhealthy required
coverage. Expose only authorized warnings through existing client surfaces.
Hide other tenants, source details and database errors.

## 6. Acceptance and rollout

- Compare the raw and published results against hand-checked fixtures with
  two tenants sharing feed IDs, repeated activity, empty days, month ends,
  partial intervals, combined filters, late arrivals, moved and deleted
  groups. Include zero rows, denied fields and a revoked grant.
- Race two publishers with concurrent readers. Inject failure after staging,
  during deletion and before commit. Verify rollback, timeout, retry,
  unchanged IDs, complete reads, isolated scopes and accurate status.
  Require zero wrong totals, leaks, duplicate groups or unexpected empty
  results. Count transport failures separately. Include a small deterministic
  PostgreSQL fixture in CI.
- Publish a rerunnable benchmark with seed, distribution, versions, host,
  memory limits and query plans. Compare raw and published PostgreSQL and
  Onto reads on 1M and 10M rows with one and four clients. Run at least
  ten reads per client. Record correctness, failures, median, p95, throughput,
  peak memory and refresh duration. Require all 40 concurrent summary reads
  to succeed under the trial's 4 GiB pool limit and a lower median than raw
  Onto on the same host. Keep the raw comparison isolated from service traffic.
- Compare full change-aware writes and locked monthly replacement for
  at least 200 accelerated refreshes with unchanged, sparse and high churn inputs.
  Include vanished groups. Track dead tuples, table and index bytes, vacuum
  activity, lock waits and reader p95. The trial grew from 1.16 to 67.28 MiB
  under rapid replacement. Investigate sustained growth before release.
  Do not prescribe a production vacuum interval from this test.
- Document provisioning, scheduling, backfill, credentials, failure recovery
  and rollback. Run the dashboard in parallel with its existing query until
  results match. Roll back by switching the dashboard to its authorized
  previous query and stopping the refresh job. Preserve published data for
  diagnosis. Verify existing projects work unchanged without a refresh role.

Keep DataFusion for existing queries. Defer general SQL pushdown, additional
storage engines, streaming updates and a built-in scheduler.
