# Onto v0.24.0 — Data freshness and scheduled monitoring

**Draft for review · 23 December 2026**

An inventory feed can answer every request while serving yesterday's stock.
An operator needs to see whether the source was readable, whether its newest
update was recent enough and whether anyone is still checking. A user or
agent should see the same warning before relying on that inventory.

## 1. Walkthrough

In an empty directory, save this proposed `ontology.yaml`.

```yaml
objects:
  inventory:
    source: inventory.csv
    key: sku
    properties: {sku: {}, available: {}, updated_at: {}}
    freshness:
      field: updated_at
      max_age: 2h
      check_every: 15m
purposes:
  planning:
    reads: [inventory.*]
  picking:
    reads: [inventory.sku, inventory.available]
actions: {}
```

Start with an old feed and run the proposed commands.

```sh
printf 'sku,available,updated_at\nA12,7,2020-01-01T00:00:00Z\n' > inventory.csv
onto status
onto status --refresh --check
```

The first command reports **Never checked** without opening the CSV. The
second exits 1 and reports a successful read with stale data.

```text
Object       Last check   Source     Data       Monitor
inventory    just now     reachable  stale      current
  Newest updated_at exceeds the 2h limit. Check the upstream inventory job.
```

1. Run `onto serve --local planning`. Open inventory in Explorer and confirm
   the stale warning is visible alongside the records. Leave the server running.
2. In a second terminal in the same directory, simulate a supplier update.

   ```sh
   printf 'sku,available,updated_at\nA12,9,%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > inventory.csv
   onto status --refresh --json --check
   ```

3. Expect exit 0. Refresh status in Explorer without restarting Onto. Confirm
   **Fresh** and the check time. Fetch records again to see the new quantity.
   A status refresh alone must never imply that displayed rows were reloaded.
4. Compare MCP `describe` under both purposes. Planning sees the status.
   Picking sees neither the timestamp field nor any monitoring metadata.
5. Move the CSV aside and repeat the live check. Expect exit 1 and an
   unavailable source with unknown freshness. Restore the file and rerun to
   recover. With the scheduler stopped, a saved check older than 15 minutes
   must display **Overdue** even if the last read succeeded.

Target under two minutes from the first command to seeing recovery in
Explorer. Use a controlled clock for the overdue test.

## 2. What the operator declares

Add an optional `freshness` mapping to a local source object. Its three keys
are required together. Reject unknown keys, duplicate definitions, derived
objects and shared projects with this mapping during offline validation.

- `field` names a declared property on the same object. Require a direct
  source timestamp. Reject identifiers, justification-only fields and action
  targets. Never use corrected values, file modification time, fetch time,
  cache age or snapshot time as the source timestamp.
- `max_age` is the largest acceptable age of the newest upstream update.
- `check_every` is the largest acceptable age of the observation. It does
  not schedule a job. Set it above the expected interval plus normal runtime.

Both durations are positive whole numbers followed by one of `s`, `m`,
`h` or `d`. Use elapsed UTC seconds, with 24 hours per day. Reject zero,
fractions, signs, compound units and overflow. No implicit thresholds.
A project without rules can still check connectivity and schema. Report
freshness and cadence as `unconfigured` and keep existing MCP output intact.

Preserve rules in Author round trips. Show the dependency when editing the
property. Include rule changes in the configuration diff and flag newly
visible monitoring metadata for policy review. A guided rename of the
monitored property requires manual review in this release. Never drop the
rule to make validation pass. Existing projects need no migration.

## 3. How a check works

`onto status --refresh` honors `ONTO_DIR`. Require a trusted local project.
Reject shared projects before connecting. Use the configured read-only
connectors, credential handling and limits. Never start an interactive
login, prompt for a password or print credentials. An unattended account
must already have access. Preserve normal noninteractive refresh behavior.

Check every configured source object, including those without a freshness
rule. Group reads by workbook and HTTP collection as ordinary reads do.
Bypass response caches, honor retry delays and require complete pagination.
Reuse [drift checks](schema-drift.md) for declared columns, types and keys.
Do not require a schema baseline or run rename discovery. Read only what
the check requires where the connector supports projection. Do not execute
actions, apply corrections, create an edit store or advance recorded history.

Evaluate these signals independently for each object.

| Signal | States | Meaning |
|---|---|---|
| Source | `reachable`, `auth_required`, `forbidden`, `unavailable`, `incompatible`, `unknown` | Outcome of the last attempted read and contract check |
| Data | `fresh`, `stale`, `unknown`, `unconfigured` | Age of the newest valid source timestamp |
| Monitor | `current`, `overdue`, `never_checked`, `unconfigured` | Whether the operator has recent evidence |

Use authentication or permission labels only for explicit provider evidence.
A timeout, rate limit or partial response cannot establish freshness. A
missing declared column or invalid key is incompatible. On failure replace
the previous success for that object and set configured data to unknown.
Continue independent objects within the run budget. Attribute a shared
fetch failure to every dependent object. If a global limit prevents a
complete report, fail the run without publishing partial results.

Accept offset-qualified RFC 3339 text and timezone-aware native timestamps
where the reader preserves the instant. Convert offsets to UTC. Reject
ambiguous local times, date-only strings, spreadsheet serials and guessed
epoch units. Ignore nulls. An empty or all-null feed, any malformed non-null
value or any future timestamp gives unknown freshness with a safe reason.
An invalid timestamp alone does not imply a connection failure.

Use one UTC observation time per completed read. Compute the maximum valid
timestamp across all source rows. At exactly `max_age` the data remains
fresh. At exactly `check_every` the observation remains current. Recompute
both ages on every display, including saved reports. Once overdue, suppress
any current freshness claim and label the source result as historical.
A clock earlier than the recorded check invalidates the observation.

This measures recent activity somewhere in the feed. One updated SKU says
nothing about completeness or the age of every SKU. Explain this in help
and the Explorer detail. Derived objects receive no inferred freshness.

## 4. CLI, persistence and scheduling

```text
onto status [--refresh] [--json] [--check]
```

Plain status reads local configuration and the last report only. It works
during outages without credentials or a writable directory. It never opens
sources, initializes a keyring or creates state. Missing evidence gives
unknown source health and never checked for configured monitors.

Publish a single bounded, versioned report under `.onto/status.json` after
a complete refresh, including completed checks with unhealthy results.
Protect the directory and file as private operator state. Reject linked or
unsafe paths. Use a same-directory private temporary file and atomic
replacement. Serialize refreshes with a nonblocking project lock. A competing
writer exits 2 before reading sources. Never block readers on a network call.
An interrupted run leaves the last complete observation to age normally.

Bind observations to the project, ontology revision, object and source
binding, including stable identities available without a connection. Never
reuse evidence across changed configurations or known alias changes.
Use fingerprints without secrets. Document that a replacement behind an
unchanged locator may be undetectable. Missing or mismatched evidence needs
a refresh. Reject oversized, malformed or unsupported reports. A fresh run
may replace a corrupt regular file. Never follow paths from report contents.

Keep only check times, expiry times, binding fingerprints, states and fixed
reason codes. A freshness expiry can reveal the newest update time. Treat
the report as sensitive. Store no rows, keys, raw provider errors, URLs,
tokens or SQL. Keep it outside source scans, Git and temporal snapshots.

Emit one JSON document with `version`, `evaluated_at` and an `objects` array
sorted by object name. Use UTC RFC 3339 times, null for unavailable times
and stable machine-readable states. For example, a completed stale check
could produce the following report.

```json
{
  "version": 1,
  "evaluated_at": "2026-12-23T10:00:00Z",
  "objects": [
    {
      "object": "inventory",
      "checked_at": "2026-12-23T10:00:00Z",
      "source": "reachable",
      "data": "stale",
      "monitor": "current",
      "reason": "max_age_exceeded"
    }
  ]
}
```

| Exit | Contract |
|---|---|
| 0 | Complete report without `--check`, or every source reachable and every configured rule fresh and current |
| 1 | With `--check`, any failed or unknown source, missing evidence, stale or unknown configured data, or overdue monitor |
| 2 | Usage, configuration, lock, storage, global limit or internal failure. Empty stdout and a sanitized diagnostic on stderr |

Return the same report on exits 0 and 1. No rules means connectivity and
contract checks still count. An empty source set is a configuration error and exits 2.
Use `onto status --refresh --json --check` in trusted CI with read-only
credentials. A separate `onto status --check` can detect a missed schedule.

For the walkthrough, run every five minutes under the same OS account and
project as Explorer. This example uses cron.

```cron
*/5 * * * * ONTO_DIR=/srv/inventory /usr/local/bin/onto status --refresh --json --check
```

Use the actual absolute executable path. Configure credentials outside the
command. Route nonzero exits to the existing job monitor and protect logs.
Document the equivalent systemd oneshot and timer. No built-in scheduler,
background process, synchronization, alert delivery or automatic retries
beyond existing connector behavior.

## 5. Explorer and MCP

Add optional `objects.<name>.status` to local HTTP and stdio MCP `describe`.
Use the current fixed purpose and ordinary read checks for both the key and
the monitored field. Require an explicit freshness rule. Omit the entire
member when either field is denied, requires justification, has a correction
that could be bypassed, or the visible row scope cannot be established.
Never broaden access to explain an omission. No global counts, hidden
dependencies, operator reasons, source locations or raw timestamps from rows.

Return only `checked_at`, `data`, `monitor` and a coarse `source` value of
`reachable`, `unavailable` or `unknown`. Hide detailed failure causes.
Reevaluate the saved report on each describe call. Missing, corrupt or
mismatched evidence yields unknown status for eligible objects without
breaking describe. Never connect to a provider from describe. Keep tool
lists, shared MCP, preview mode and existing query and action contracts
unchanged. Warnings are advisory. Existing validation and access checks
still govern whether a read or action can proceed.

Explorer uses that same response. Show a text label and check time in the
object list and record view. Distinguish a stale feed, a failed read and
an overdue check. Provide **Refresh status** to reread saved evidence and
preserve filters, selection and unsaved input. Expire positive indications
while the page stays open by periodically rereading describe or dropping
them when recency cannot be verified. Ignore late responses after a session
change. Keep reports out of browser storage. Expose no live refresh endpoint.
If a broken source prevents local server startup, direct the operator to
the CLI. Keep existing startup checks intact.

## 6. Release gates

1. Automate the walkthrough with a fixed clock. Cover both exact boundaries,
   expiry without another scan, clock rollback, recovery, missing reports
   and a scheduler that stops. Verify all exit codes and stable JSON.
2. Exercise offsets, future values, nulls, empty sources, invalid text,
   duplicate keys, schema changes and one recent row among old rows. Prove
   a correction, file touch or successful fetch cannot make old data fresh.
3. Cover files, database fixtures, Excel, mocked Sheets and paginated HTTPS.
   Check expired credentials, forbidden responses, rate limits, warm caches,
   failed later pages and independent healthy sources. No live grants in CI.
4. Race refreshes and readers. Interrupt publication, reject publication if configuration changes
   during a scan, move the project, replace an alias and supply linked,
   corrupt or oversized files. Verify no partial reports or sensitive logs.
5. Compare both MCP transports and Explorer for allowed, denied, wildcard
   and justification-only access. Test a historical correction, an invisible
   object, no rules and shared mode. Count provider requests during describe.
6. Verify keyboard access at desktop and 390 CSS pixels, status changes
   without restart, retained navigation and stale responses after disconnect.
   Exercise the documented schedule in a minimal environment and check the
   existing drift, policy, authoring and snapshot suites.
