# Onto v0.26.0 — Data quality rules and anomaly detection

**Draft for review · 23 December 2026**

A supplier can send a fresh, readable file with half the listings missing
and every remaining price doubled. An operator should see what broke, how
far the feed moved from a known good delivery and whether to investigate
before anyone relies on it.

## 1. Walkthrough

In an empty directory, save this proposed `ontology.yaml`.

```yaml
objects:
  Listing:
    source: listings.json
    key: id
    properties: {id: {}, price: {}, status: {}}
    quality:
      check_every: 15m
      rules:
        priced: {field: price, required: true}
        positive: {field: price, min: 1}
        lifecycle: {field: status, allowed: [active, sold, withdrawn]}
      anomalies:
        volume: {metric: row_count, change_pct: 25}
        typical_price: {metric: median, field: price, change_pct: 30}
        missing_price: {metric: missing_rate, field: price, increase_pp: 5}
        statuses: {metric: new_categories, field: status}
purposes:
  planning:
    reads: [Listing.*]
  public:
    reads: [Listing.id, Listing.status]
actions: {}
```

Create a healthy delivery and inspect the proposed reference values.

```sh
cat > listings.json <<'JSON'
{"id":1,"price":100,"status":"active"}
{"id":2,"price":100,"status":"active"}
{"id":3,"price":200,"status":"sold"}
{"id":4,"price":200,"status":"sold"}
JSON
onto status --refresh --check
```

All three rules pass. Expect four rows, median 150, 0% missing prices and
two distinct statuses. The comparisons show `unbaselined` and exit 1.
Review the figures and the delivery, then copy the printed promotion
command with its actual observation ID.

```sh
onto status --promote Listing --observation YOUR_OBSERVATION_ID
onto status --check
```

The saved check now exits 0. Replace the delivery with two valid rows.

```sh
cat > listings.json <<'JSON'
{"id":1,"price":300,"status":"active"}
{"id":2,"price":300,"status":"withdrawn"}
JSON
onto status --refresh --check
```

```text
Listing  reachable  quality current
  PASS  priced, positive, lifecycle
  WARN  volume         4 → 2 rows        down 50% (limit 25%)
  WARN  typical_price  150 → 300         up 100% (limit 30%)
  PASS  missing_price  0% → 0%
  WARN  statuses       1 new category
```

Expect exit 0. Withdrawn is allowed but new to this feed. Repeat the
refresh and expect the same warnings. Change the first price to -1 and
refresh again. Expect exit 1, one violation of `positive` and no promotion
offer. Planning sees a quality failure in Explorer and MCP. Public sees
no quality metadata. Restore the original delivery and refresh to clear
the findings without touching the baseline.

## 2. What operators declare

Add an optional `quality` mapping to local source objects. Require
`check_every` using the [freshness duration syntax](source-freshness.md)
and at least one named rule or anomaly. Quality ages independently of
freshness. Neither requires the other. Names are unique within the object
across both maps and identify checks in reports and reviews.

Reject empty maps, duplicate names, unknown keys, conflicting options,
undeclared dependencies, derived objects and shared projects offline.
Use direct, declared properties. Exclude identifier-protected fields.
Check physical types when available and report incompatible inputs as
unknown at refresh. Never silently convert text to numbers.

Each rule counts violating source rows. Zero violations passes. Report
each rule separately even when one row fails several checks.

| Example rule body | Violation |
|---|---|
| `{field: email, required: true}` | Null or text empty after trimming whitespace |
| `{field: reference, unique: true}` | Every occurrence of a repeated nonmissing value, including the first |
| `{field: price, min: 1, max: 500000}` | Outside either inclusive numeric bound. Allow either bound alone |
| `{field: status, allowed: [active, sold]}` | No exact match in a nonempty list of distinct, same-type scalar values |
| `{link: agent, exists: true}` | A populated foreign key has no target under the declared link's normal join semantics |
| `{assert: "sale_price <= list_price"}` | The row's SQL predicate evaluates to false or null |

Use one form per name. Reject inverted or nonfinite bounds. Except for
`required` and SQL, skip missing values as defined above. Compare populated
values without trimming or case folding. Pair a link check with `required`
on its `via` property to disallow missing references. A failed target read
or invalid target key makes the link check unknown. Never count an
unavailable target as an empty table. Existing source key checks still apply.

Parse assertions as a single boolean SQL expression over the current
row. Allow declared column references, literals, comparisons, arithmetic,
boolean operators, parentheses and null tests. Validate the parsed tree
against that list before planning. Reject statements, functions, subqueries,
external references and unsupported syntax. Evaluate locally with Onto's
SQL engine. Execution errors yield unknown, never a partial count. Keep
SQL and provider diagnostics out of reports.

## 3. What counts as unusual

Compare each complete observation to one explicitly approved observation
of the same object. No training window or automatic threshold selection.

| Metric | Inputs and comparison |
|---|---|
| `row_count` | Count all rows. Warn on an absolute relative change greater than `change_pct` in either direction. |
| `median` | Sort populated finite numeric values, averaging the middle pair for even counts. Apply the same relative test. |
| `missing_rate` | Missing rows divided by all rows, expressed as a percentage. Warn only when the increase exceeds `increase_pp` percentage points. |
| `new_categories` | Count distinct populated text values absent from the approved set. Warn on any addition. Removals alone pass. |

Require `field` except for row count. Require exactly the threshold shown
for each metric, finite and nonnegative, at most 100 for percentage points.
Compare before display rounding. Relative change is
`100 × abs(current - baseline) / abs(baseline)`. From zero, any nonzero
value warns and displays the absolute change. Equal values always pass.

An empty readable source has zero rows and no row violations. Its missing
rate and median are unknown. An all-missing nonempty column has 100%
missing and no median. An empty category set is valid. Nonfinite numeric
inputs or unrepresentable results make the affected numeric check unknown.
Bound exact category sets to 1,000 distinct values per metric. On overflow
report unknown with a fixed reason. Never sample or truncate to claim a pass.

## 4. Refresh, review and promotion

Extend the [existing status workflow](source-freshness.md#4-cli-persistence-and-scheduling).
Use the same trusted project, connectors, cache bypass, scheduler, resource
limits and writer lock. Evaluate against the same complete upstream reads
as source health and freshness, before corrections. Reuse target reads for
links. Reads across systems need not represent a single instant. Never
update sources, edit history, snapshots or grants.

- `onto status --refresh` replaces the latest observation, including failed
  reads. Keep the approved reference unchanged. Evaluate independent checks
  even when another fails. Partial reads provide no usable metrics.
- Plain `onto status` evaluates saved evidence offline. Show the check time,
  baseline time, named results, violation counts, observed and reference
  metrics, thresholds and safe reasons. For categories show counts only.
  After `check_every`, mark quality overdue and suppress current verdicts.
  Equality is current. Missing evidence or a clock reversal gives unknown.
- Offer promotion only for an object with anomalies, a current complete
  observation, reachable dependencies, passing rules and fresh data when
  freshness is configured. Allow warnings and first-time comparisons.
  Show the existing baseline and proposed replacement side by side.
- `onto status --promote OBJECT --observation ID` works offline under the
  same lock. Bind the opaque ID to the exact refresh, object, configuration
  and prior baseline revision. Recheck eligibility under lock. Reject stale,
  replayed, mismatched or ineligible requests with exit 2 and no mutation.
  Disallow combining promotion with refresh or check. Replace only that
  object's complete baseline atomically and recompute its comparisons.
  Preserve the original observation time. Promotion cannot renew a check.

Keep the latest observation and one approved reference per object in
private, bounded, versioned status state. Preserve the existing path safety,
atomic publication and nonsecret binding checks, including linked targets.
Invalidate comparisons on changed ontology or source identity. Require a
new review after invalidation. A changed feed behind an unchanged locator
may be undetectable. Never silently discard a corrupt baseline on refresh.
Fail with recovery guidance to move damaged state aside and rebaseline.

Store only required aggregates, timestamps, fingerprints, check names,
states and reason codes. For category membership use keyed digests with a
private project-local random key outside the report. A lost key invalidates
membership evidence. Treat aggregates and digests as sensitive. Never save
or emit sample rows, record keys, category labels, SQL, credentials or raw
connector errors. Exclude state from Git, discovery and history.

## 5. CLI and consumer contracts

Keep existing status flags and exit behavior. Projects without quality
configuration retain their existing output and readable v1 reports. For
quality projects emit version 2 JSON with the existing object members and
an additional `quality` member on configured objects. Include `monitor`,
`baseline_at`, nullable `promotion_id` and named `rules` and `anomalies`
maps. Use UTC timestamps, null for unavailable numbers and stable reason
codes. For example, these are entries in the two maps.

```json
{
  "rules": {"positive": {"state": "pass", "violations": 0}},
  "anomalies": {"volume": {"state": "warn", "current": 2, "baseline": 4, "change_pct": 25, "delta_pct": -50}}
}
```

Rules return `pass`, `fail` or `unknown`. Anomalies return `pass`, `warn`,
`unbaselined` or `unknown`. Missing required evidence takes precedence
over an absent baseline. Preserve all findings in mixed results.

| Exit | Meaning |
|---|---|
| 0 | Report produced without `--check`, successful promotion, or all existing gates pass with at most anomaly warnings |
| 1 | With `--check`, any existing failure, rule violation, unknown check, overdue monitor or missing required baseline |
| 2 | Invalid invocation or configuration, rejected promotion, lock, storage or global execution failure |

Scheduled jobs can inspect JSON for warnings even on exit 0. Do not
introduce a scheduler, alert service, automatic repair or query gate.

In local Explorer and MCP `describe`, expose only a coarse quality verdict
and check time. Use `fail` before `unknown` before `warn` before `pass`,
mapping missing baselines to unknown. Show overdue evidence as unknown.
Reevaluate saved status on refresh without fetching records. Keep freshness
visibility independent.

Require unrestricted rows and unconditional read access to every involved
key and field, including SQL operands and both ends of checked links.
Apply existing correction-history safeguards. If any dependency is hidden
or uncertain, omit quality entirely, including badges and totals. Never
expose counts, thresholds, names, baselines or promotion controls to these
clients. Keep shared and preview behavior unchanged.

Preserve configuration through Author edits and export. Show dependencies
in drift and policy review. Require manual review for affected renames.
Keep assertion text private by default in assisted authoring and require
explicit inclusion like other SQL. Review proposed rule changes in the
draft. A model cannot run checks or promote observations.

## 6. Release checks

- Automate the walkthrough, including saved checks with sources removed,
  warning-only success, repeated warnings, failure and recovery. Verify
  scheduled JSON output and document the initial nonzero exit.
- Cover nulls, blanks, duplicate groups across batches, boundary equality,
  negative and zero baselines, odd and even medians, empty inputs,
  category overflow and new values without leaking labels.
- Exercise missing references, failed target reads, disallowed SQL,
  expression errors, source corrections and partial pagination. Confirm
  shared reads do not fetch the same collection twice.
- Race review against refresh and another promotion. Test expiry, changed
  bindings, interrupted writes, lost keys, damaged state and v1 projects.
  Verify a failed promotion leaves the prior reference intact.
- Compare authorized and restricted Explorer and MCP output, including
  filtered targets, corrected fields and hidden SQL dependencies. Check
  Author round trips, assisted context previews and drift diagnostics.
