# Onto v1.3.0 — Reliable dashboard reads and incremental refreshes

**Draft for review · 23 December 2026**

A dashboard can ask for fresh data across an explicit range of months in
one authenticated call. An operator can refresh one affected brand without
recomputing every other brand or blocking new source writes. Both features
work independently. Full monthly refresh remains the default and the
reference result.

This extends [materialized aggregates](materialized-aggregates.md) and
the [v1.2 dashboard example](../../examples/aggregates/README.md).
Keep the [v1 compatibility guarantees](../reference.md#compatibility-for-v1).
No new service, scheduler, dependency, application write path or MCP
publication tool. No automatic installation of triggers or indexes.

## 1. What the pilot found

The dashboard pilot checks `describe` and then calls `query`. A month can be
removed or a refresh can fail between those calls. Ordinary queries
intentionally allow a previous complete publication after a failed refresh.
A dashboard that requires fresh data needs a stronger read contract.

In short synthetic PostgreSQL trials with 10M runs, four writers targeting
40 transactions per second in total and four authenticated readers, a
single hot brand took 4,236 ms to refresh monthly and 105 ms with an
append-only outbox. When every transaction touched 100 brands, source
write p95 was 23 ms monthly, 3,015 ms with a shared pending key per brand
and 22 ms with the outbox. Writers waited on the publisher's unique keys.

The prototype tracked updates only, omitted Onto's publication ledger and
retained 6.07 MiB of events and acknowledgements in 12 seconds at peak.
Treat these as design evidence. Repeat the comparison with the shipped
transaction, cleanup and realistic mixed writes before enabling it.

A separate 270-second soak processed 1,043,600 events. The prototype
retained 79.4 MiB after draining both tables and running VACUUM. It used
a separate acknowledgement table and cleanup worker. Measure the simpler
delete-on-publication design below independently.

## 2. One checked dashboard read

Add a read-only MCP tool `query_fresh` for shared principals with a readable
materialized object. Use a distinct tool so older servers cannot silently
ignore a new argument on `query`. A client requiring this guarantee must
stop if the tool is absent. Never retry through ordinary `query`.

```json
{
  "object": "daily",
  "from_month": "2025-11",
  "through_month": "2026-11",
  "format": "json",
  "sql": "SELECT sum(total_runs) AS runs FROM daily WHERE venture_id = 11 AND feed_channel = 'rss' AND day BETWEEN DATE '2026-11-15' AND DATE '2026-11-30'"
}
```

- Require the object, SQL and inclusive calendar endpoints in canonical
  `YYYY-MM` form. Reject invalid or reversed ranges, unknown fields and
  unsupported sources. Reuse `query` formats, justification, audit,
  resource limits, field masking and identifier checks. Derive tenant and
  purpose exclusively from the authenticated session.
- Bind only the named summary to the SQL execution context. Require the
  query to reference it. Reject other sources, including through aliases
  or subqueries. Filter the source projection to the requested months
  before evaluating SQL. The client declares the entire history it needs.
  It can narrow the dates further in SQL. Never infer coverage from SQL.
- Reuse the existing PostgreSQL read-only repeatable-read transaction.
  Check definition, ledger and rows on the same connection and snapshot,
  including all batches. Validate even when the plan would return no rows.
  Do not use cached metadata or a separate `describe` call. Keep caller
  SQL in DataFusion and bind the date and tenant predicates in PostgreSQL.
- Require exactly one compatible, successfully published ledger row for
  each requested month, including empty months. Require no failed last
  attempt and a valid `covered_at` within the object's `max_age` at the
  snapshot. Reject future timestamps. Unrelated months cannot satisfy or
  invalidate the requested interval. Preserve object-wide revision checks.
- On failure return a sanitized tool error without rows. Distinguish
  incomplete coverage, stale data and failed publication for authorized
  objects. Hide inaccessible objects, tenant details and database errors.
  Success uses the existing query result shape. A verified empty result
  is valid.

Freshness measures the age of verified source coverage. Pending changes
can exist within that time budget. Independent month publications can
have different coverage times. This guarantee covers one read snapshot,
not a synchronized upstream import or writes committed after that snapshot.
Keep ordinary `query`, `get` and `describe` behavior unchanged.

## 3. Opt in to change tracking

Extend the existing object in [ontology.yaml](../../examples/aggregates/ontology.yaml).
The optional block selects one declared dimension that partitions the
calculation into independent groups within a tenant and month.

```yaml
materialize:
  input: reporting.daily_input
  date: day
  dimensions: [venture_id, feed_channel, client_type]
  max_age: 2h
  incremental:
    dimension: venture_id
    outbox: reporting.daily_changes
```

```sh
onto refresh daily --tenant north --month 2026-11 --full
onto refresh daily --tenant north --month 2026-11
onto status --check --json
```

The application or DBA provisions one dedicated PostgreSQL outbox per
target in the source database. Require an immutable generated bigint primary
key `id`, non-null text `tenant`, first-of-month date `month` and
`created_at timestamptz NOT NULL DEFAULT clock_timestamp()`. Add a nullable
column named and typed like the selected dimension. A null dimension marks
the entire tenant-month for rebuild. Index tenant and month. Never enforce
uniqueness on a pending business key. Validate names, types, constraints,
collations and distinct relations before publication. Include tracking
configuration in the revision only when enabled so existing projects keep
their current revision.

Source writers append events in the same transaction as the mutation.
Only the publisher may consume events. Grant it SELECT and DELETE on this
outbox in addition to existing grants. Keep the MCP reader free of outbox
access. No event payloads, keys or cross-tenant counts in MCP responses.

| Source change | Required invalidation |
|---|---|
| Insert, correction or deletion | Every affected tenant, month and brand, including the deleted row's former scope |
| Date, feed, brand or tenant move | Both old and new scopes, even when one becomes empty |
| Feed reassignment, channel or client type edit | All affected historical months under both mappings |
| Bulk replacement or uncertain affected keys | Full markers for every potentially affected tenant-month |

Only enable this mode when every mutation path participates, including
concurrent mapping and run updates. Serialize conflicting mapping changes
at source or conservatively invalidate the whole affected range. A
runs-only trigger is insufficient. If the affected range is unknowable,
suspend incremental jobs and rebuild every registered slice after restoring
tracking. Record full markers before resuming jobs. An empty outbox
cannot prove an unobserved write never happened.

## 4. Publish and recover

Use the existing bounded target lock and one repeatable-read publication
transaction. Acquire the lock before taking the source snapshot. On a
serialization failure roll back and retry from a new snapshot. Capture
visible event IDs for exactly this tenant-month in a temporary relation
when tracking is enabled. Skip all outbox operations for monthly-only jobs.
Deduplicate dimension values separately. Keep the events until the final
write phase. A source writer must never wait for a publisher to release
a pending business key.

| Condition, in priority order | Action |
|---|---|
| Incompatible revision, invalid tracking schema, unavailable input, missing registration or uncertain source completeness | Fail without publishing or consuming events. Follow the reviewed rebuild procedure for changed definitions. |
| Tracking disabled, first build, failed prior attempt, `--full`, full marker, or nonempty work covering all groups | Stage the complete tenant-month using the existing monthly path. |
| Healthy initialized slice with affected keys | Recompute each affected key for the whole month, across every channel, client type and day. |
| Healthy initialized slice without events | Advance verified coverage and attempt time only. Preserve publication time, counts and IDs. |

If work is pending and no published key lies outside the captured set,
use full mode. This test needs no scan of raw history. Never hard-code the trial's brand count.
A known tracking gap with complete source data requires full
recomputation. A failed source read must never be treated as an empty month.

1. Keep the tenant predicate and `onto.refresh_month` bounds. Join the
   reviewed input to the affected keys for sparse work. Verify the plan
   restricts expensive computation early. Use full mode for calculations
   that depend on other brands or require untracked history.
2. Validate the staged grain and scope. Apply the existing null-safe
   changed-only writes. Restrict deletion to the captured keys in sparse
   mode, including keys with no surviving input. Preserve unaffected IDs.
3. Update the ledger for the **whole slice**. Record snapshot coverage
   conservatively, separate from commit time. Delete exactly the captured
   event IDs in this transaction, including on full rebuilds. Verify the
   acknowledgement count. Never use a sequence cutoff, timestamp cutoff
   or blanket queue deletion. Concurrent and late commits remain pending.
4. Commit rows, ledger and acknowledgements together. On failure roll
   back all three. Preserve the previous publication and the existing
   guarded failure record. A retry after a lost reply must be idempotent.

Retain the existing refresh counts. For opted-in jobs report mode
(`full`, `incremental` or `checked`), reason, consumed events and distinct
keys. Expose pending counts through operator status using publisher
credentials only. Report unavailable counts as unknown. Keep pending work
separate from staleness. Monitor pending count, oldest pending event age,
table and index sizes, and vacuum activity. Use `created_at` only for age,
never for acknowledgement or freshness.
Never expire unconsumed events. Schedule periodic `--full` reconciliation
outside Onto and compare with the authorized raw query.

## 5. Acceptance and rollout

- In isolated PostgreSQL CI race a checked read with publication, rollback,
  failed refresh and removed registration. Require complete old or new
  results, or a documented error. Test an expired month, an empty month,
  a missing interior month, unrelated stale months, overlapping tenant IDs,
  denied fields, a revoked grant and SQL attempting a second source.
- Compare every group with full recomputation after inserts, late first
  runs, deletes, moves, historical remaps, bulk invalidation, no-op checks
  and repair. Verify unchanged IDs, complete counts and untouched scopes.
  Force failure after event capture, row changes and acknowledgement.
  Test source rollback, two publishers, timeout and retry.
- Hold a publication open for two seconds. A same-brand writer must commit
  within a 250 ms lock timeout on the isolated fixture. Commit event IDs
  1 and 3 before capture, then 4 and delayed 2. Only 1 and 3 may be
  consumed. The next refresh must converge and drain the backlog.
- Benchmark 1M and 10M runs with one and four authenticated readers and
  four writers targeting 40 transactions per second combined. Compare
  monthly and incremental modes for idle, one hot brand, ten brands and
  full churn. Repeat each scenario at least three times. Report refresh
  median, read and write p95, committed throughput, lag, errors, plans,
  index cost and outbox size after draining and vacuuming. Require exact
  parity, faster sparse updates, no publisher-induced writer lock waits
  and no sustained backlog at the chosen deployment load.
- Pause publication under load, resume while writers continue and measure
  catch-up time. Repeat the cycle to verify that retained space is reused.
  Report peak and post-vacuum bytes separately from pending event counts.
  Never require an empty queue to occupy zero bytes.
- Run the read-only dashboard pilot with `query_fresh` over all 13 months.
  Preserve application-level brand authorization and the November 15–30 fixture
  with seven runs and six successes. Reject foreign and all-brand requests.
  Test a missing registration without a separate metadata preflight.
  Keep production traffic unchanged.

Deploy checked reads first against an existing monthly target. For the
incremental pilot, enable tracking before backfill, publish a separate
target and ledger, reconcile every month, then switch the reviewed policy.
Keep the previous monthly job current during comparison. Roll back by
switching back to the verified monthly target. For a temporary repair,
use `--full` without changing the definition. Never discard pending events
during cutover or claim coverage for a month that was skipped.
