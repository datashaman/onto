# onto

A small, purpose-bound ontology layer over files. You describe your data once in `ontology.yaml`
(objects, links, derived objects, actions), and every read and write goes through it:

- **Reads are filtered by purpose.** Unreadable fields come back as NULL. Objects with no readable
  fields return zero rows. Fields tagged `identifier` also need a nonblank justification.
  Rules are compiled to [Cedar](https://www.cedarpolicy.com/) policies.
- **Writes only go through actions.** An action names the fields it may set and SQL rules the
  result must pass. Edits are appended to a Postgres log that cannot be updated or deleted, and
  are overlaid on the source data at read time.
- **Agents get the same rules over MCP.** `onto mcp <purpose>` serves `describe`, `query`, `get`
  and one tool per allowed action, with the purpose fixed by whoever starts the server.
- **Every access is lineage.** Each query, get and action can emit an
  [OpenLineage](https://openlineage.io/) event (e.g. to [Marquez](https://marquezproject.ai/)).

Queries are SQL ([DataFusion](https://datafusion.apache.org/) dialect) over local or `s3://`
Parquet and JSON files.

## Quick start

Needs Rust and a Postgres database for the edit log (the schema is created on first use):

```sh
docker run -d --name onto-db -e POSTGRES_USER=onto -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1:54329:5432 postgres:16-alpine
export DATABASE_URL=postgres://onto@127.0.0.1:54329/onto

cargo build
./target/debug/onto query owner "SELECT * FROM streetstats"
./target/debug/onto get owner Listing 1
./target/debug/onto act listing-maintenance CorrectPrice 1 '{"price": 125000}' "typo in the price"
```

```
onto policies                                          # print the generated Cedar policies
onto query <purpose> <sql> [justification]
onto get <purpose> <Object> <key> [justification]      # one object, links followed one step
onto act <purpose> <Action> <key> <params-json> <reason>
onto mcp <purpose>                                     # MCP server over stdio
```

## The ontology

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

See [`ontology.yaml`](ontology.yaml) for the full demo.

Unknown configuration fields are rejected. Actions reserve `key` and `reason` for their arguments,
so neither can appear in `set`. Each rule must return one Boolean value and only true passes.
The edit log stores floating-point inputs as text to preserve the exact representation used
for validation. Reads cast edits back to the source column type.

Derived objects are computed from the full data and governed by their own grants, so a purpose
can be given aggregates without the rows behind them. Tag any derived column that carries an
identifier.

## Sources

| Source | Read as |
|---|---|
| `data/x.parquet` | one Parquet file |
| `data/x.json`, `.json.gz`, `.json.zst` | newline-delimited JSON, optionally compressed |
| `data/x/` (trailing `/`) | a folder of part files: Parquet, or JSON with `format: json` |

Folders follow the Spark/Athena layout: part files with or without an extension, anything starting
with `_` or `.` skipped (`_SUCCESS`, `.crc`, `_temporary/`), and `key=value` folders become text
columns. Filters on those columns skip the other folders. JSON parts can mix plain, `.gz` and `.zst`.

Any of these can be an `s3://bucket/...` path. Credentials come from the standard `AWS_*`
environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
`AWS_REGION`, and `AWS_ENDPOINT` / `AWS_ALLOW_HTTP` for S3-compatible stores). Profiles and SSO in
`~/.aws/config` are not read; export them first with
`eval "$(aws configure export-credentials --format env)"`. S3 listings are cached for 60 seconds,
column types per file, and scans use the listed sizes instead of a request per file.

## Agents (MCP)

```sh
claude mcp add onto-listings \
  -e DATABASE_URL=postgres://onto@127.0.0.1:54329/onto \
  -e ONTO_DIR=/path/to/onto \
  -- /path/to/onto/target/debug/onto mcp listing-maintenance
```

The agent sees only the tools and fields its purpose allows, and its edits are logged as
`<user> via mcp`. Tools carry MCP annotations (read-only vs destructive) so clients can decide
what needs approval.

## Configuration

| Variable | Purpose |
|---|---|
| `DATABASE_URL` | Postgres for the edit log (required) |
| `ONTO_DIR` | folder holding `ontology.yaml`; relative sources resolve from here (default: current directory) |
| `OPENLINEAGE_URL` | send lineage events to `$OPENLINEAGE_URL/api/v1/lineage` (http only) |
| `AWS_*` | S3 access, see above |

Successful queries and gets append one entry per identifier field evaluated to `audit.log`
in the ontology folder, including identifiers used in filters and linked objects.

## Tests

```sh
createdb -h 127.0.0.1 -p 54329 -U onto onto_test   # once
TEST_DATABASE_URL=postgres://onto@127.0.0.1:54329/onto_test cargo test
```

Tests write real edits. They check that `TEST_DATABASE_URL` connects to a dedicated database
named `onto_test` before setting up the schema. If `DATABASE_URL` is set, it must use a different
database name, even on another server.

## Limits

This is a prototype. Each request rebuilds every object from its sources, the edit overlay re-reads
the whole edit history, `audit.log` is a local file, and the user is `$USER` over local stdio.
Places that take a known shortcut are marked `shortcut:` in the code.

## License

[MIT](LICENSE)
