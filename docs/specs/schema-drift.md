# Onto v0.23.0 — Schema drift and guided migration

**Draft for review · 23 December 2026**

When a supplier changes a column, an operator should be able to answer three
questions before deploying. What changed? Which consumers could break? Can I
repair the mapping without exposing a new field or losing corrections?

## 1. Walkthrough

In a disposable local project, create two tables.

```sh
sqlite3 shop.db "CREATE TABLE orders (id TEXT PRIMARY KEY NOT NULL, customer_id TEXT);
CREATE TABLE customers (id TEXT PRIMARY KEY NOT NULL);
INSERT INTO orders VALUES ('001','007');
INSERT INTO customers VALUES ('007');"
```

Save this as `ontology.yaml`.

```yaml
objects:
  orders:
    source: sqlite://./shop.db#orders
    key: id
    properties: {id: {}, customer_id: {}}
    links:
      customer: {via: customer_id, to: customers}
  customers:
    source: sqlite://./shop.db#customers
    key: id
    properties: {id: {}}
purposes:
  sales:
    reads: [orders.id, orders.customer_id, customers.id]
  support:
    reads: [orders.id, customers.id]
actions: {}
```

Run the proposed commands. Keep the baseline outside the source directory.

```sh
onto drift --baseline schema.json
sqlite3 shop.db 'ALTER TABLE orders RENAME COLUMN customer_id TO client_id'
onto drift --from schema.json --check
```

Expected report, exit 1.

```text
Breaking   orders.customer_id removed (text)
Review     orders.client_id added (text)
Possible rename    customer_id → client_id
  Only removed and added columns of this type on orders
Affected   orders.customer via customer_id
           sales reads orders.customer_id
```

1. Run `onto drift --from schema.json --review`. Confirm the connection
   prompt and open Author with the private operator token.
2. Inspect the evidence. Confirm with the supplier that the meaning is
   unchanged. Accept the rename. Review the removal of the old public field
   and the grant of the new one to sales. Support still cannot follow the link.
3. Download the YAML, inspect the diff and replace the disposable file.
   Run `onto doctor --connect` and `onto serve --local sales`. Follow order
   `001` to customer `007`. Update any external queries using the old name.
4. Capture `schema.next.json`, review it alongside the YAML and replace
   `schema.json` explicitly. Repeat the check and expect exit 0.

Target under two minutes from detecting the break to downloading a validated
draft, given confirmation of the business meaning. No source rows change.

## 2. Comparison contract

Honor `ONTO_DIR` for the project. Resolve explicit paths from the invocation
directory. Require a trusted local project and operator access. Reject shared
configurations and invalid YAML before connecting. A missing live column
must not prevent loading an otherwise valid definition for diagnosis.

- `onto drift` compares live sources with declared properties and explicit
  types. Report other columns as **unmapped**, never as newly added. Explain
  that historical type changes and previous undeclared fields need a baseline.
- `onto drift --baseline FILE` records a complete, validated starting schema.
  Create a private regular file exclusively. Refuse existing paths and
  symlinks. Leave no partial output on failure. Never refresh it during a scan.
- `onto drift --from FILE` compares that schema with current source metadata
  and checks the current YAML against the live sources independently. Repairing
  YAML cannot erase the historical change. Moving a source or changing a
  binding requires explicit review and a fresh baseline.
- Allow `--json` and `--check` on either comparison. Require a baseline for
  interactive `--review`, which excludes both flags. Never prompt in CI.
  Baseline capture takes no other options.

Use deterministic versioned JSON for the baseline. Record each source object,
its binding fingerprint, key and sorted physical columns with normalized
types and declared nullability where available. Include unpublished columns
to distinguish additions from deliberate omissions. Bind to the configured
locator and stable table or sheet identity where available, excluding secrets
and volatile file contents. A fingerprint cannot detect every replacement
behind an alias. Treat schema names as private metadata. Never include row
samples, value hashes, credentials, raw URLs, SQL or connection strings.
Validate size, version, unique names, types and structure before use. A
baseline supplies comparison data only and cannot select a source to open.

## 3. Detection and impact

Use the same readers, name rules, partition fields and type normalization as
ordinary reads. Inspect source schema before property projection or correction
overlays. Cover CSV, newline-delimited JSON, Parquet, Excel, Google Sheets,
SQLite, PostgreSQL, MySQL, MariaDB and configured HTTP collections. Preserve
connector restrictions, timeouts, pagination and resource limits. Use fresh
reads. Label inferred types and distinguish unknown from a concrete type.
A sparse response or all-null column cannot prove removal or a safe rename.
For schemaless data, report observed differences as uncertain when absence
or type cannot be established. Never suggest a rename from uncertain data.

| Finding | Check result |
|---|---|
| Column order changes, equivalent normalized types | Clean |
| New unpublished column, including under a wildcard grant | Informational, leave unpublished |
| Removed or changed column unused by either reviewed or current definitions | Informational |
| Missing declared property, incompatible type, missing table or invalid key | Breaking |
| Changed binding, uncertain compatibility or incomplete dependency analysis | Review required |
| Authentication failure, timeout, malformed input or incomplete scan | Error |

Record which columns were published at capture so a later YAML edit cannot
downgrade a breaking removal. Treat any published type or nullability change
as requiring review unless proven incompatible, in which case it breaks.
Check key presence, uniqueness and non-null values with existing validation.
Do not mistake permission errors for missing tables. Ignore ordinary row
changes that leave the contract intact.

For each finding list affected objects, keys, outgoing and incoming links,
explicit and wildcard purpose grants, action targets, set fields and rules.
Follow derived SQL dependencies transitively using existing planning and
lineage where possible. Label potential dependencies separately from proven
references. If planning fails, identify the unresolved consumers and require
review. Do not execute actions or infer safety from a text search. External
SQL, MCP clients and application code are outside this analysis.

## 4. Guided repair

Offer a suggestion only for one removed published property and one newly
added, unmapped column of the same known type within the same unchanged
source binding. Require a unique pairing in both directions. Show the names,
type and reason together. Keep the removal and addition visible until the
operator accepts or dismisses the suggestion. Never match on row values.

Reuse the [Author review flow](visual-ontology-authoring.md) and
[relationship discovery handoff](relationship-discovery.md). Keep ordinary
`onto author` offline. Explain before connecting that review reads sources
and will recheck them at export. Pass only operator metadata and the opening
YAML through the authenticated loopback session. Allow keyboard review,
dismissal and undo. Keep the configured source fixed.

An accepted rename changes the public property name. Preserve its type and
tags, update exact link `via` references and explicit reads, and leave wildcard
expressions unchanged. Show the exact YAML diff, effective access changes
for every purpose and broken external field name. Require explicit approval
of each replacement grant. Keep [policy diff](policy-safety.md) independent.
It must still report the removal and addition, including wildcard expansions.

Block guided replacement for keys, name collisions, action or SQL dependencies,
stored corrections to the field, uncertain edit history or unresolved impact.
Explain the blocker and identify the manual work. Never rewrite SQL, actions,
edit logs, recorded versions or snapshots. Preserve existing temporal coverage
rules. New columns require independent field and permission review.

Before download, recheck the opening file, baseline, source identities,
schema and correction eligibility. Validate the exact draft against live
sources, links and policy rules. Block stale or invalid exports and keep
the draft visible. Require a fresh review after drift. External sources can
still change after validation. Download only, with no automatic deployment,
source writes, baseline updates or access changes.

## 5. Automation

A complete comparison exits 0. With `--check`, exit 1 for any breaking or
review-required finding. Suggestions never lower severity. Exit 2 on errors,
leave stdout empty and give a sanitized diagnostic on stderr. Buffer the
bounded report until all sources finish. Never present partial success.

Emit one JSON document on exits 0 and 1 with `version`, `basis`
(`ontology` or `baseline`), `findings` and `suggestions`. Order findings by
object, column and kind. Include kind, severity, object, nullable column,
before and after types and sorted affected references with certainty.
Suggestions identify object, old and new names and evidence. Use empty
arrays for clean results. Escape untrusted names in every output format.

Run `onto drift --from schema.json --json --check` on trusted runners with
read-only source access. Keep live credentials out of untrusted pull requests.
Use disposable sources in repository CI. Leave offline `onto diff`, the
policy action, Explorer and MCP unchanged.

## 6. Release gates

1. Automate the walkthrough, including the initial clean check, exit 1,
   denied support traversal, export, old baseline still failing and reviewed
   replacement passing. Test desktop and 390-pixel keyboard workflows.
2. Exercise each connector with additions, removals, type changes and
   reordered columns. Include sparse HTTP pages, mixed file parts, Sheets
   tab replacement, duplicate keys and numeric-looking text such as `007`.
3. Verify deterministic JSON and all exit codes. Fail the last source,
   supply a malformed baseline and interrupt capture. Check for leaked
   values, partial files, overwritten files and unexpected network calls.
4. Test ambiguous candidates, identifier tags, wildcard grants, incoming
   links, derived chains, action rules and existing corrections. Confirm
   blocked cases cannot be exported through a direct request.
5. Change YAML, baseline, source schema and corrections independently during
   review. Reject stale downloads. Verify ordinary Author remains offline
   and the policy check still detects new access.
6. Document baseline handling, trusted CI setup, manual repair and rollback.
   Restore a compatible source and YAML together before replacing a baseline.
   Reverting YAML alone cannot restore a removed source column.
