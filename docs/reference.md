# Onto reference

## Compatibility for v1

These guarantees apply throughout v1.x. Upgrade from v0.29.0 or an earlier
v1.x release with all writers stopped. The [migration guide](migration.md)
describes the first upgrade. See the [v1.0.0 report](release-1.0.0.md)
for the candidate status and versions tested.

| Interface | Compatibility commitment |
|---|---|
| Projects | Existing valid ontology and test files retain key types, grant and denial semantics, identifier justifications and action rules. |
| CLI | Preserve documented commands, flags, exit codes, stdout and stderr roles, JSON fields, types and nullability. Preserve text keys including leading zeros, large integer keys and cursor semantics. |
| MCP | Preserve supported transports, tool names, required inputs, response shapes, purpose and tenant boundaries, confirmations and retry behavior. |
| Stored data | Within the documented upgrade window preserve edits, audit history, recorded versions, reconciliation decisions, approvals and retry bindings. Issued IDs still resolve in their original scope. |

Accept additional optional response fields. Treat IDs and cursors as opaque.
Avoid parsing help text or depending on internal tables or experimental
client APIs. New required inputs, changed meanings, wider default access
and lost history are breaking changes. Document deprecations and migrations
before major-version removals. Security fixes may immediately narrow unsafe
access with a documented impact and a regression test.

Stop all writers before migration. Mixed-version writers and downgrading
in place are unsupported. Restore a matching [backup](usage.md#back-up-and-restore)
with the original binary and reconcile later writes separately.

## CLI reference

Run `onto --version` to print the installed version without loading a project.
Run `onto` for commands grouped by task. Use `onto --help` or
`onto <command> --help` (also `-h`) outside or inside a project. Help
does not open data sources. Later argument values such as the key in
`onto get local Customer --help` are treated as data.

[Get started](#get-started) · [Check access](#check-access) ·
[Read and change records](#read-and-change-records) · [Check sources](#check-sources) ·
[Connect and operate](#connect-and-operate)

### Get started

#### onto demo

Try a temporary project without changing your files.

- `onto demo [--interactive [--output <file>]]`

#### onto init

Create a local project or discover data.

- `onto init` — read-only synthetic starter
- `onto init --playground` — synthetic starter with price corrections
- `onto init '<Google Sheets URL>'` — terminal only
- `onto init --guided <directory>` — select files, keys and grants in a terminal
- `onto init --guided <./FILE.xlsx|sheets://alias|database> [--schema NAME]`
- `onto init <directory> [Object=key ...]`
- `onto init --draft NAME SOURCE [scripted discovery options]`
- `onto init <./FILE.xlsx|sheets://alias> [--sheet NAME ...] [Object=key ...]`
- `onto init https://host/path --alias NAME [--auth bearer|api_key|none] [--items FIELD] [--object NAME] [--cursor PARAM FIELD | --offset PARAM LIMIT SIZE | --next FIELD PARAM] [Object=key]`
- `onto init sqlite://./FILE [--table NAME ...]`
- `onto init <postgres|mysql|mariadb>://alias --schema NAME [--table NAME ...]`

#### onto auth

Manage Google Sheets sign-in.

- `onto auth login google` — browser login for read-only Sheets
- `onto auth status google` — local readiness only, zero when ready
- `onto auth logout google` — remove the local grant

#### onto author

Open the local editor and export a draft.

- `onto author` — offline local editor and YAML export
- `onto author --assist [--new]` — optional conversational editor

#### onto doctor

Check configuration, probe connections, preflight a shared candidate or scan source ACLs.

- `onto doctor [--connect|--preflight|--data]`

### Check access

#### onto test

Run offline policy tests or local metric checks against live data.

- `onto test` — includes [shared record fixtures](shared-service.md#test-record-access-offline)
- `onto test transforms` — check derived keys and optional assertions in `onto.transforms.yaml`
- `onto test metrics [--details]` — local, reads live data using `onto.metrics.yaml`

#### onto metrics

List the measures and grain visible to a purpose as JSON. This runs offline.

- `onto metrics PURPOSE`

#### onto explain

Explain a field grant or denial.

- `onto explain <purpose> <Object.field>`

#### onto policies

Print generated Cedar policies.

- `onto policies` — print the generated Cedar policies

#### onto compare

Compare two purposes offline.

- `onto compare <left-purpose> <right-purpose> [--json]` — offline local access comparison

#### onto diff

Review policy changes against a revision or file.

- `onto diff <revision> [--json] [--check] [--details]`
- `onto diff --from <file> [--json] [--check] [--details]`

### Read and change records

#### onto get

Read one record by key.

- `onto get <purpose> <Object> <key> [justification] [--at <version>]`

#### onto query

Run read-only SQL. See [query output](#query-output) for CSV and NDJSON exports.

- `onto query <purpose> <sql> [justification] [--format table|csv|ndjson] [--at <version>]`

#### onto act

Record a validated correction without changing the source.

- `onto act <purpose> <Action> <key> <params-json> <reason>`
- `onto act <purpose> --batch <steps-json> <reason> [--preview]`

See [atomic corrections](usage.md#commit-several-corrections-together) for the step format.

#### onto history

Inspect local or tenant-scoped edit history.

- `onto history <Object> <key>`
- `onto history <dataset> <tenant> <Object> <key>` — shared operator history

#### onto snapshot

Capture data or list recorded versions.

- `onto snapshot create` — print a new baseline version
- `onto snapshot list` — published snapshots as JSON lines

#### onto changes

Compare one record across versions.

- `onto changes <purpose> <Object> <key> --from <version> --to <version> [--impact]`

#### onto events

Read the private operator event feed.

- `onto events [--after <cursor>] [--follow]`

### Check sources

#### onto build

Publish a derived object and its configured dependencies from a local project.
See [planning and testing](usage.md#plan-and-test-sql-transforms) and [incremental builds](usage.md#merge-keys-or-replace-partitions).
Choose [local Parquet](usage.md#build-sql-transforms-to-parquet),
[S3](usage.md#publish-to-s3) or a [database table](usage.md#publish-to-a-database).

- `onto build <Object>|--all [--plan|--check|--full|--verify]`
- `onto build --plan` — preview all targets in dependency order

#### onto refresh

Publish one tenant-month of a PostgreSQL aggregate.

- `onto refresh <object> --tenant <tenant> --month YYYY-MM [--full]`

#### onto status

Show saved checks, refresh or approve a quality baseline.

- `onto status --promote OBJECT --observation ID [--json]` — approve reviewed quality measurements
- `onto status [--refresh] [--json] [--check]` — saved or live local source checks

#### onto discover

Suggest relationships by scanning current local data.

- `onto discover --links [purpose]`

#### onto drift

Check schema changes or save a baseline.

- `onto drift [--from FILE] [--json] [--check]` — local source schema and impact
- `onto drift --baseline FILE` — new private schema file
- `onto drift --from FILE --review` — connected rename review in Author

#### onto conflicts

Review upstream changes under local corrections.

- `onto conflicts <purpose> [<Object> <key>]`

#### onto reconcile

Match identities across sources and review decisions.

- `onto reconcile PURPOSE VIEW [--json] [--check]` — inspect identity candidates
- `onto reconcile PURPOSE VIEW --review` — interactive decision
- `onto reconcile PURPOSE VIEW --preview-json` — read a JSON object with the scan revision, action and reason from stdin. Generated IDs are provisional.
- `onto reconcile PURPOSE VIEW --confirm-json` — submit the same input after review with `acknowledge: true` for competing matches. Revalidates against the current revision and records the decision. The CLI caller is responsible for previewing first.
- `onto reconcile PURPOSE VIEW --history ID [--json]`
- `onto reconcile PURPOSE VIEW --history-pair ANCHOR SOURCE MEMBER [--json]`

### Connect and operate

#### onto serve

Start shared HTTP or use --local for Explorer and MCP.

- `onto serve --local [purpose]` — local HTTP MCP and explorer
- `onto serve` — shared HTTP MCP

#### onto mcp

Serve one purpose over stdio.

- `onto mcp <purpose>`

#### onto approvals

Inspect or decide shared action requests.

- `onto approvals <list|unsettled>`
- `onto approvals <show|approve|reject|reconcile|cancel> <approval-id>`

#### onto projection

Verify or rebuild current corrections from edit history.

- `onto projection <check|rebuild>` — local current edits
- `onto projection check --all-tenants` — configured shared dataset
- `onto projection <check|rebuild> <dataset> <tenant>` — shared current edits

#### onto runs

Inspect [activity runs](usage.md#trace-an-agent-investigation) as JSON.

- `onto runs --purpose PURPOSE list`
- `onto runs --purpose PURPOSE show ID`
- `onto runs --purpose PURPOSE events ID`
- `onto runs --purpose PURPOSE export ID --format json`

For a shared operator, replace `--purpose PURPOSE` with
`DATASET TENANT ACTOR CLIENT PURPOSE`. Use the subject and client ID from
the assignment. Local commands inspect the current user's MCP runs.

#### onto audit

Inspect local identifier reads, or a shared decision or receipt.

- `onto audit` — local identifier reads as JSON
- `onto audit <dataset> <tenant> <request-id-or-receipt-or-approval-id>` — shared operator decisions

#### onto inspect

Export a tenant inspection to a file.

- `onto inspect <dataset> <tenant> --output <file>`

### Query output

The default table aligns columns across the whole result. Onto stages the
rows in memory up to 1 MiB and then uses a temporary file. Allow enough
temporary disk space for large tables.

```sh
onto query local 'SELECT id, name FROM customer' --format csv > customers.csv
onto query local 'SELECT id, name FROM customer' --format ndjson > customers.ndjson
```

CSV includes one header and writes nulls as empty fields. NDJSON writes one
JSON object per line with explicit nulls. Both formats stream to stdout unless
the session has access to identifier fields. In that case Onto stages the
export until the query and required audit writes succeed. A direct stream
can contain partial results if a later batch fails. Check the exit status
before using an export. Put `--format` before `--at` for snapshot queries.

See [recorded versions](usage.md#recorded-versions) for capture requirements, coverage gaps and backups.

See [compare purposes](usage.md#compare-purposes) for the difference between
schema visibility, relationship traversal and an action grant.

See [Describe an ontology in plain language](usage.md#describe-an-ontology-in-plain-language) for model setup and privacy.

See [Reconcile records across sources](usage.md#reconcile-records-across-sources) for matching, field provenance and reviewer permissions.
See [Check data quality](usage.md#check-data-quality) for rule violations, anomaly warnings and baseline approval.
See [Monitor source freshness](usage.md#monitor-source-freshness) for rules, exit codes and scheduling.

## The ontology

In `ontology.yaml`, each source object declares a key and the properties it exposes.
Links refer to another object's key. A purpose grants reads, and each action names
the purposes allowed to run it. This excerpt shows the structure.

```yaml
objects:
  Listing:
    source: data/listings/          # folder of Parquet part files
    key: listing_id
    properties:                     # only these columns exist; others are dropped
      listing_id: {}
      street_id: {}
      price: {}
      agent_id: {}
      dt: {}                        # from dt=YYYY-MM-DD partition folders
    links:                          # many-to-one; describe turns these into joins
      agent: { to: Agent, via: agent_id }
  Agent:
    source: data/agents.json
    key: agent_id
    properties:
      agent_id: {}
      name: { tags: [personal] }
      phone: { tags: [personal, identifier] }   # readable only with a justification
  StreetStats:                      # derived: SQL over other objects, read-only
    sql: SELECT street_id, count(*) AS listings, sum(price) AS total_price FROM listing GROUP BY street_id
    key: street_id
    properties: { street_id: {}, listings: {}, total_price: {} }

purposes:
  owner:
    reads: ["*"]                    # everything (identifiers still need a justification)
  listing-maintenance:
    reads: [Listing.*, Agent.agent_id, Agent.name, StreetStats.*]

actions:
  CorrectPrice:
    on: Listing
    set: [price]
    rules: ["price > 0", "price < 100000000"]   # SQL over the object as it would be after the edit
    purposes: [listing-maintenance]
```

See [`ontology.yaml`](../examples/listings/ontology.yaml) for the full demo.

Unknown configuration fields are rejected. Actions reserve `key` and `reason` for their arguments,
so neither can appear in `set`. Each rule must return one Boolean value and only true passes.
The edit log stores floating-point inputs as text to preserve the exact representation used
for validation. Reads cast edits back to the source column type.

Derived objects are computed from the full data and governed by their own grants, so a purpose
can be given aggregates without the rows behind them. Tag any derived column that carries an
identifier.

## Materialized aggregates

For a shared PostgreSQL object, see the [dashboard example](../examples/aggregates/README.md).
Only operator commands use `<ALIAS>_REFRESH_DATABASE_URL`. Run
`onto refresh OBJECT --tenant TENANT --month YYYY-MM [--full]` once per registered
month. The tenant must be assigned in the project. The publisher and
reader use distinct roles on the same named database and endpoint.

Use [`query_fresh`](../examples/aggregates/README.md#require-fresh-coverage-in-one-read)
to check and read one summary within an inclusive range of calendar months
in the same snapshot. Ordinary `query` still allows stale publications.
[Optional change tracking](../examples/aggregates/README.md#refresh-changed-brands-only)
requires a dedicated transactional outbox. `--full` forces a monthly rebuild.

For shared projects with materialized objects, `onto status` reads live
publication metadata. Adding `--refresh` is equivalent. Neither command
writes. Use `--json` for the objects array with per-tenant state and
monthly details. With change tracking, `pending` reports the tenant backlog
using publisher credentials or null if unavailable. Times are UTC Unix seconds. With `--check`, every state
other than fresh exits 1. Configuration or usage errors exit 2.

## Sources

| Source | Read as |
|---|---|
| `rest://shop` | [REST collection](usage.md#read-rest-collections) with an `http` block and typed properties, local projects only |
| `xlsx://./operations.xlsx#orders` | project-relative [Excel workbook](usage.md#read-excel-and-google-sheets) and exact worksheet name |
| `sheets://sales/42` | [Google spreadsheet](usage.md#read-excel-and-google-sheets) alias and numeric tab ID |
| `sqlite://./business.db#orders` | existing project-relative SQLite table |
| `mysql://shop/sales/orders` | MySQL table via `SHOP_DATABASE_URL` |
| `mariadb://shop/sales/orders` | MariaDB table via `SHOP_DATABASE_URL` |
| `postgres://crm/sales/orders` | PostgreSQL table via `CRM_DATABASE_URL` |
| `data/x.csv` | local UTF-8 with unique headers, text columns, empty cells as NULL |
| `data/x.parquet` | one Parquet file |
| `data/x.json`, `.json.gz`, `.json.zst` | newline-delimited JSON, optionally compressed |
| `data/x/` (trailing `/`) | a folder of part files: Parquet, or JSON with `format: json` |

Folders follow the Spark/Athena layout: part files with or without an extension, anything starting
with `_` or `.` skipped (`_SUCCESS`, `.crc`, `_temporary/`), and `key=value` folders become text
columns. Filters on those columns skip the other folders. JSON parts can mix plain, `.gz` and `.zst`.

Use filesystem paths for local files. Unknown URL schemes fail validation.
Parquet and JSON sources can use an `s3://bucket/...` path without embedded credentials, query strings or fragments. Use object paths in place of presigned URLs. Credentials come from the standard `AWS_*`
environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
`AWS_REGION`, and `AWS_ENDPOINT` / `AWS_ALLOW_HTTP` for S3-compatible stores). Profiles and SSO in
`~/.aws/config` are not read; export them first with
`eval "$(aws configure export-credentials --format env)"`. S3 listings are cached for 60 seconds,
column types per file, and scans use the listed sizes instead of a request per file.

## Configuration

| Variable | Purpose |
|---|---|
| `<ALIAS>_SPREADSHEET_ID` | Google document ID for the alias |
| `<ALIAS>_ACCESS_TOKEN` | optional external Sheets OAuth token, overrides [browser login](usage.md#sign-in-to-google-sheets) |
| `<ALIAS>_BUILD_DATABASE_URL` | Dedicated PostgreSQL, MySQL or MariaDB writer for `onto build` |
| `ONTO_BUILD_AWS_*` | [S3 build credentials and region](usage.md#publish-to-s3) |
| `<ALIAS>_DATABASE_URL` | PostgreSQL, MySQL or MariaDB source connection, for example `CRM_DATABASE_URL` |
| `<ALIAS>_HTTP_URL` | Exact public HTTPS collection endpoint for the uppercase alias |
| `<ALIAS>_ACCESS_TOKEN`, `<ALIAS>_API_KEY` | REST bearer token or X-API-Key, selected by `http.auth` |
| `DATABASE_URL` | PostgreSQL edit log, required for shared projects |
| `ONTO_STRIPE_TEST_KEY` | Server-only Stripe test key for sandbox refund actions |
| `ONTO_SERVER`, `ONTO_SERVER_CA` | HTTPS origin for the reviewer CLI and optional private CA PEM file |
| `ONTO_LISTEN` | Numeric loopback address, default `127.0.0.1:0` locally or `127.0.0.1:8080` for shared HTTP |
| `ONTO_LOCAL_TOKEN` | Client only. Load from the private file printed by `serve --local` |
| `ONTO_OAUTH_CLIENT_ID`, `ONTO_OAUTH_CLIENT_SECRET` | Service credentials for token introspection |
| `ONTO_OAUTH_CA` | Optional PEM bundle to replace the default introspection trust roots |
| `ONTO_DIR` | folder holding `ontology.yaml`; relative sources resolve from here (default: current directory) |
| `OPENLINEAGE_URL` | send lineage events to `$OPENLINEAGE_URL/api/v1/lineage` (HTTP or HTTPS, redirects disabled) |
| `AWS_*` | S3 access, see above |

Set `OPENLINEAGE_URL` to emit [OpenLineage](https://openlineage.io/) events for local
queries, gets and actions to a service such as [Marquez](https://marquezproject.ai/).

Successful local queries and gets append one entry per identifier field evaluated to the `audit`
table in the edit store (SQLite or PostgreSQL), including identifiers used in filters and linked
objects. The table is append-only. `onto audit` prints its entries in order. An `audit.log` file
left by an earlier version is imported on the next command and kept as `audit.log.imported-<time>`.

## Limits

Local projects trust the operator to choose the purpose and use `$USER` for attribution.
Anyone who can launch the local CLI can select any configured purpose. Onto checks the record’s latest edit ID when appending a local correction.
A competing edit during validation invalidates the write. Direct CLI and agent
actions still operate on the latest record at validation time. Use preview and
confirmation to detect intervening changes after review. Onto cannot lock an
external source file or independent source database atomically with the edit log.

Reads rebuild objects from their sources and re-read the matching edit history.
Size shared workloads for the filtered rows to fit in memory.
Places that take a known shortcut are marked `shortcut:` in the code.
