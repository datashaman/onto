# onto

Give AI agents permission to correct a record while keeping sensitive fields hidden. You describe your data once in `ontology.yaml`
(objects, links, derived objects, actions), and every read and write goes through it:

- **Reads are filtered by purpose.** Unreadable fields come back as NULL. Objects with no readable
  fields return zero rows. Fields tagged `identifier` also need a nonblank justification.
  Rules are compiled to [Cedar](https://www.cedarpolicy.com/) policies.
- **Writes only go through actions.** An action names the fields it may set and SQL rules the
  result must pass. Edits are appended to a SQLite or PostgreSQL log and
  are overlaid on the source data at read time.
- **Agents get the same rules over MCP.** `onto mcp <purpose>` serves `describe`, `query`, `get`
  and one tool per allowed action, with the purpose fixed by whoever starts the server.
- **Shared projects bind access to identity.** [`onto serve`](#shared-mcp-service) assigns a tenant and purpose to each verified OAuth subject and client.
- **Humans can [review shared corrections](#review-shared-corrections).** Preview an edit and require approval when it crosses a threshold.
- **Agents can [request sandbox refunds](#refund-a-stripe-test-charge).** Finance reviews high-value requests and reconciles uncertain results.
- **Local projects support lineage.** Each query, get and action can emit an
  [OpenLineage](https://openlineage.io/) event (e.g. to [Marquez](https://marquezproject.ai/)).

Queries are SQL ([DataFusion](https://datafusion.apache.org/) dialect) over local or `s3://`
Parquet and JSON files, local CSV files and PostgreSQL tables.

See the [product and release specifications](docs/specs/readme.md) for the roadmap and acceptance criteria, including the [local HTTP setup](#explore-a-local-project).
For the current release, see [policy review](#review-policy-changes), [MCP client results](docs/compatibility.md) and the [operator checklist](docs/validation.md).

## Quick start

Install with [Homebrew](https://github.com/datashaman/homebrew-tap) on Apple silicon
macOS or x86-64 Linux with glibc 2.38 or newer.

```sh
brew install datashaman/tap/onto
onto demo
```

You can also [download a prebuilt binary and checksum](https://github.com/datashaman/onto/releases/latest).
Run `onto demo` from any directory. It uses bundled
files and a temporary SQLite database, ignores project and service settings, and
checks each result. [Replay the terminal recording](examples/listings/demo.cast) with `asciinema play examples/listings/demo.cast`.

To build from this checkout and try the [listings example](examples/README.md), run these commands from the repository root.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
onto demo
cd examples/listings
onto explain listing-maintenance Agent.phone
onto test
onto query owner "SELECT * FROM streetstats"
```

### Explore a local project

This walkthrough uses the v0.12.0 explorer.
Start in an empty directory. The starter writes two synthetic CSVs, a linked
ontology, policy tests and a `.gitignore`. It refuses to overwrite anything.

```sh
mkdir onto-starter && cd onto-starter
unset ONTO_DIR DATABASE_URL
onto init
onto serve --local
```

Open the printed **Explorer** URL. Open the private file named in the
printed `cat` command and paste its contents into **Access token**.
Connect and **Listing** opens on **Records**. Search for `120000` and press
Enter. Open key **1** and follow **Agent 7 · Ana Pop**. The phone stays
hidden even with a justification. Choose **Back** twice to return to the
filtered list. **Clear** restores both listings.

- **Records** shows ten rows per page. Search and filter apply across the
  displayed columns on all pages. Select a column heading to sort. CSV
  values sort as text. A hidden or protected key leaves the preview read-only
  without links to individual records.
- **By key** opens a known record. Use **View JSON** for the raw response.
  Supply a justification for a single read when required.
- **Graph** maps visible objects and their named links. Select a node or
  its entry in the list to browse records.
- **SQL query** lets you run a custom read. Try this example

```sql
SELECT listing_id, price FROM listing ORDER BY listing_id LIMIT 2
```

Bare `onto init` creates a read-only project. Try the [action playground](#preview-and-save-a-local-correction)
to edit a synthetic listing. **Agents with the same token can run advertised
actions directly, bypassing the browser confirmation step.** For an existing project, skip initialization.
From the repository root try `ONTO_DIR=examples/listings onto serve --local listing-maintenance`.
Choose a purpose explicitly when several exist. Discovery with `onto init ./data`
still grants nothing. Review the grants and run `onto test` before serving.

To connect an agent, run the printed `export ONTO_LOCAL_TOKEN` command in a
second terminal. Use the printed Codex configuration or Claude Code registration
and start the client in that shell. Check `/mcp`. Onto changes no client settings.
When done, remove the Codex block or run `claude mcp remove onto` in the client
project, then `unset ONTO_LOCAL_TOKEN`. See [tested clients](docs/compatibility.md).

Use local HTTP only on one trusted user's machine. Never proxy, tunnel or publish
the port. Local audit uses the OS environment. The token gives no individual
identity. Each launch inherits the environment, including `DATABASE_URL` if set
for PostgreSQL edits. Otherwise edits persist in `.onto/edits.sqlite`. If a reply
is lost, inspect `onto history <Object> <key>` before repeating an edit.

Refreshing clears results and reconnects using the token in this tab’s
`sessionStorage`. If storage is blocked, enter the token again after refreshing.
Use **Disconnect** to clear it explicitly. Browsers may restore closed tabs
or copy their storage when duplicating them. Ctrl-C stops the server and removes
the token file on normal exit. Restart for policy or purpose changes. SIGHUP
does nothing locally. Load the new token and update client URLs on restart.
Set `ONTO_LISTEN=127.0.0.1:8787` to keep the port fixed.
[Service limits](deploy/README.md#service-limits) apply to HTTP requests.

Choose [stdio](#agents-mcp) for a client-managed subprocess, local HTTP for
your browser and agents, or [shared HTTP](#shared-mcp-service) for a team.
Stop local serving before adding a security block. Follow the
[deployment kit](deploy/README.md) and [security contract](docs/specs/security.md)
to configure tenant keys, OAuth assignments, HTTPS and a separate PostgreSQL
edit store. Local identities and edits do not migrate automatically.

### Preview and save a local correction

Use v0.12.0 in a new empty directory. The playground creates 12 synthetic
listings, three agents and one permitted action. Your existing projects stay unchanged.

```sh
mkdir onto-playground && cd onto-playground
unset ONTO_DIR DATABASE_URL
onto init --playground
onto test
onto serve --local
```

1. Connect to the printed Explorer URL using the private token file. Open Listing **1** and select **CorrectPrice**.
2. Enter `-1` and a reason, then choose **Preview**. The positive-price check fails. No edit is saved.
3. Enter `125000` and preview again. Check the change from `120000` to `125000`, both rule results and your reason.
4. Choose **Confirm price change** once. The receipt identifies the saved edit. Check the updated listing and use **Back** to return to the refreshed records.

The CSV stores prices as text. The playground accepts decimal digits representing
a whole number from 1 through 99999999. Onto stores corrections in the edit
log and leaves the CSV untouched. Verify the receipt from the same directory
with `onto history Listing 1`.

A preview lasts five minutes in the current session. Changing the draft or
starting another preview requires a new review. If the record changes, reread
it and preview again. If a reply is lost, check history before repeating an
edit. If a receipt is visible but the record failed to refresh, **Retry** only
repeats the read.

### Walk through a refund offline

With v0.7.0, run `onto demo --interactive` in a terminal. Type `submit`, `approve`, then `reconcile` to see how a lost response is resolved. Try `reject` instead of approving to see zero provider writes. This uses synthetic data and simulated roles, storage and provider responses. No network or credentials are needed.

Add `--output demo.html` for a self-contained browser report. Quit at a review or reconciliation prompt to inspect an unresolved example. The next run starts fresh.

### Try your own files

Start in an empty directory. For a standalone example, create
a small CSV file and inspect the generated permissions.

```sh
mkdir data
printf 'id,name,phone\n001,Ana,5550101\n002,Ion,5550102\n' > data/Customer.csv
onto init ./data
onto test
onto explain local Customer.phone
```

In `ontology.yaml`, replace `reads: []` with `reads: [Customer.id, Customer.name]`.
In `onto.tests.yaml`, change the expected result for `Customer.id` to `allowed`
and add the second case below. Running the original test after broadening the
grant will fail until you review that change.

```yaml
cases:
  - { purpose: local, read: Customer.id, expect: allowed }
  - { purpose: local, read: Customer.phone, expect: denied }
```

```sh
onto test
onto query local "SELECT id, name, phone FROM customer"
onto get local Customer 001
```

The query preserves the leading zeroes and returns NULL for the phone. The
single-record result omits the phone. Run `onto mcp local` to use the same grants
in a stdio client.

Discovery and local CSV reads load the dataset into memory. Discovery treats each file or part folder as one object. It checks integer and
text columns across all rows and prefers a unique, nonblank `id` or `*_id`.
Resolve ambiguous keys with `onto init ./data Customer=id Order=order_id`.
Unresolved objects are skipped. When retrying a partial import, use a fresh
directory or move your existing configuration aside. Init never replaces an
ontology or an existing test suite. Review suggested links and sensitive fields
before adding grants. Detection is incomplete. New columns stay unpublished.

### Verify and inspect

`onto explain` checks Cedar without opening a dataset. `onto test` checks the
[policy cases](examples/listings/onto.tests.yaml) without opening the edit log or contacting a
service. Action cases use the types of your supplied fixture values, so quote
CSV strings and include every field the rules need. Outcomes are `allowed`,
`denied`, `requires_justification` and `rule_rejected`. Errors and mismatches
exit nonzero. `onto history Listing 1` prints edits in order. Keep history and
explanations with the operator because they can reveal restricted information.

SQLite defaults to `.onto/edits.sqlite` in the ontology directory. Keep `.onto/`
and `audit.log` out of version control. Init adds both to `.gitignore`. The file owner can modify local state.
Set `DATABASE_URL` to use PostgreSQL. A connection failure stops the command.
Switching backends does not migrate existing edits.

## Walkthrough: correct a listing price

Imagine you run a property marketplace. A seller reports a pricing error. Your maintenance
team needs to check comparable listings and correct the price. Your outreach team needs
the agent's phone number to confirm the change.

The [demo ontology](examples/listings/ontology.yaml) points directly at local Parquet listings and streets
and a JSON file of agents. It links each listing to its street and agent by ID. To use
your own files, change the sources and map your columns in the ontology. The same
[source formats](#sources) work on S3.

### Choose a purpose

The CLI takes a purpose on each command. For an AI agent, the operator fixes the purpose
when starting the [MCP server](#agents-mcp). The demo grants these permissions:

| Operation | `owner` | `listing-maintenance` | `agent-outreach` |
|---|---|---|---|
| Read listings and street statistics | Yes | Yes | No |
| Read agent names | Yes | Yes | Yes |
| Read phone numbers | With justification | No | With justification |
| Correct a price | No | Yes | No |

### Check the listing

Run these commands from `examples/listings/` after the quick start. The first follows the
listing's links and returns the street and agent alongside the listing. The second compares
prices per square metre on the same street.

```sh
onto get listing-maintenance Listing 1
onto query listing-maintenance "
  SELECT listing_id, price, area_m2, round(CAST(price AS DOUBLE) / area_m2) AS price_per_m2
  FROM listing
  WHERE street_id = (SELECT street_id FROM listing WHERE listing_id = 1)
  ORDER BY listing_id"
```

### Confirm and record the correction

The maintenance result omits the phone number. Outreach can look up agent 100 with a
justification. Once the price is confirmed, maintenance can record the correction.

```sh
onto get agent-outreach Agent 100 "Confirm the asking price for listing 1"
onto act listing-maintenance CorrectPrice 1 '{"price": 125000}' "Agent confirmed the asking price"
onto get listing-maintenance Listing 1
onto query owner "SELECT * FROM streetstats"
```

`CorrectPrice` accepts only a price greater than zero and below 100,000,000. The final
two reads show the effect. With a fresh demo database, listing 1 goes from 120000 to
125000 and the total for Strada Lipscani rises from 330000 to 335000. The original
Parquet files stay unchanged.

### Share statistics and review activity

`StreetStats` is a read-only object computed from listings and streets. To give managers
access to the totals alone, add `management: { reads: [StreetStats.*] }` under `purposes`
and run `onto query management "SELECT * FROM streetstats"`.

| Record | What to check |
|---|---|
| `onto history Listing 1` | Who changed the price, when, why, and the previous and new values |
| Local `audit.log` | Who accessed `Agent.phone` and their justification |
| Optional OpenLineage events | Which objects a query, derivation or action read or produced |

## CLI reference

```
onto demo
onto init                                              # read-only synthetic starter
onto init --playground                                 # synthetic starter with price corrections
onto init <directory> [Object=key ...]
onto init postgres://alias --schema NAME [--table NAME ...]
onto explain <purpose> <Object.field>
onto test
onto history <Object> <key>
onto policies                                          # print the generated Cedar policies
onto query <purpose> <sql> [justification]
onto get <purpose> <Object> <key> [justification]      # one object, links followed one step
onto act <purpose> <Action> <key> <params-json> <reason>
onto mcp <purpose>                                     # MCP server over stdio
onto serve --local [purpose]                            # local HTTP MCP and explorer
onto serve                                             # shared HTTP MCP
onto approvals <list|unsettled>
onto approvals <show|approve|reject|reconcile|cancel> <approval-id>
onto history <dataset> <tenant> <Object> <key>         # shared operator history
onto audit <dataset> <tenant> <request-id-or-receipt-or-approval-id>  # shared operator decisions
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

See [`ontology.yaml`](examples/listings/ontology.yaml) for the full demo.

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
| `data/x.csv` | local UTF-8 with unique headers, text columns, empty cells as NULL |
| `data/x.parquet` | one Parquet file |
| `data/x.json`, `.json.gz`, `.json.zst` | newline-delimited JSON, optionally compressed |
| `data/x/` (trailing `/`) | a folder of part files: Parquet, or JSON with `format: json` |

Folders follow the Spark/Athena layout: part files with or without an extension, anything starting
with `_` or `.` skipped (`_SUCCESS`, `.crc`, `_temporary/`), and `key=value` folders become text
columns. Filters on those columns skip the other folders. JSON parts can mix plain, `.gz` and `.zst`.

Parquet and JSON sources can use an `s3://bucket/...` path. Credentials come from the standard `AWS_*`
environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
`AWS_REGION`, and `AWS_ENDPOINT` / `AWS_ALLOW_HTTP` for S3-compatible stores). Profiles and SSO in
`~/.aws/config` are not read; export them first with
`eval "$(aws configure export-credentials --format env)"`. S3 listings are cached for 60 seconds,
column types per file, and scans use the listed sizes instead of a request per file.

### Read PostgreSQL and join files

PostgreSQL sources require Onto v0.2.0 or later. If you installed v0.1.0 with
Homebrew, run `brew upgrade datashaman/tap/onto`.

Give a dedicated login schema usage and SELECT on the tables or columns it
needs. Onto opens read-only transactions and rejects source roles with INSERT,
UPDATE, DELETE or TRUNCATE privileges on selected tables. For TCP use
`sslmode=verify-full` and a trusted CA. Shared projects require this mode.

From an empty directory, discover tables using the source alias `crm`.
Supply the actual connection string through the environment.

```sh
export CRM_DATABASE_URL='postgres://onto_reader@localhost/crm'
onto init postgres://crm --schema sales --table customers --table orders
onto test
```

Omit the `--table` flags to inspect all readable tables in the named schema.
Discovery uses catalog metadata without sampling records. It skips tables
without a readable single-column primary key. A declared foreign key to another
selected primary key in the same schema becomes a link. For example,
`orders.buyer_id` referencing `customers.id` creates a `buyer` link.

The generated ontology stores `postgres://crm/sales/orders`. The alias maps
to the uppercase environment variable `CRM_DATABASE_URL`. Keep `DATABASE_URL`
separate for edits, or leave it unset to use SQLite. Actions never update
the PostgreSQL source. Grant access only after reviewing the generated
properties, links and identifier tags.

For a file join, create `shipping.csv` with headers `id,fee` and a row such as
`10,3`. Add this entry under `objects` in the generated ontology.

```yaml
  shipping:
    source: shipping.csv
    key: id
    properties: {id: {}, fee: {}}
```

Assuming `orders` has an integer `id` and a numeric `amount`, set the local
purpose's `reads` to `[orders.id, orders.amount, shipping.id, shipping.fee]`.
Update the corresponding denial cases in `onto.tests.yaml`, then run

```sh
onto test
onto query local "SELECT o.id, o.amount + CAST(s.fee AS INT) AS total
  FROM orders o JOIN shipping s ON CAST(o.id AS VARCHAR) = s.id"
```

The same join works in a derived object and over MCP. DataFusion runs the SQL
locally. Each query or get loads the configured columns of each table into
memory in a separate transaction. Use modest tables and expect no shared
snapshot across sources. Integers, booleans, floating-point values, dates
and fixed decimals up to 38 digits with scale between zero and precision
retain their types. Other values, including UUIDs and timestamps, use
PostgreSQL's text representation.

## Agents (MCP)

Connect an MCP client to the same demo. For example, replace `/path/to/onto` with the
absolute path to this repository when configuring Claude Code.

```sh
claude mcp add onto-listings \
  -e ONTO_DIR=/path/to/onto/examples/listings \
  -- /path/to/onto/target/debug/onto mcp listing-maintenance
```

With `listing-maintenance` over stdio, the agent can use these four tools:

| Tool | Example request |
|---|---|
| `describe` | “Which fields and actions can I use?” |
| `query` | “Compare listing 1's price per square metre with other listings on its street.” |
| `get` | “Show me listing 1 and its agent.” |
| `act_CorrectPrice` | “Set listing 1's price to 125000. The agent confirmed the asking price.” |

The server enforces the same permissions and action rules as the CLI. Agent edits are logged as
`<user> via mcp`. Tools carry MCP annotations (read-only vs destructive) so clients can decide
what needs approval.

Local HTTP also offers `preview_CorrectPrice` with the same inputs as
`act_CorrectPrice` and `confirm_CorrectPrice` with only the returned
`preview_id`. Each confirmation consumes one preview. These tools require
ordinary read access to the key and every edited field. Actions requiring
approval or provider execution stay outside the playground. See the
[action contract](docs/specs/action-playground.md) for error handling.

## Review policy changes

From a project directory compare the working ontology, including uncommitted edits, against the same path at a local Git revision. Explicit base files work outside Git. `ONTO_DIR` selects the project while the explicit file is relative to the invocation directory.

```sh
onto diff main
onto diff --from previous.yaml --json --check
onto test
```

The offline comparison evaluates effective reads and actions, including wildcard grants and identifier justifications. It also checks filters, assignments, approval thresholds, rules and source bindings. Changed SQL or complex predicates need review. It never opens source data or checks current service state. A comment-only shared policy change can still invalidate pending reviews on activation.

Plain diff returns 0 for a completed comparison. With `--check`, expansions and uncertain changes return 1. Reductions remain visible and can break callers. Errors return 2 with diagnostics on stderr. See the [version 1 JSON example](docs/specs/policy-safety.md#output-contract). Run policy tests separately to check expected behavior.

### Diagnose configuration

Run `onto doctor` for offline checks of configuration, file access, required environment settings and reviewer coverage. On a trusted host, `onto doctor --connect` also probes PostgreSQL catalogs and shared loopback health endpoints, allowing five seconds per probe. It performs no migrations or business reads. S3, actual OAuth authentication and Stripe connectivity remain untested. Warnings and skips alone exit 0, failed checks exit 1 and bad usage exits 2.

### Check pull requests

The [GitHub Action](action.yml) uses a verified v0.12.0 Linux x86-64 archive. Once the release is published, obtain the reviewed release commit and archive SHA-256 independently of the candidate branch. In a consumer repository, set `ONTO_ACTION_COMMIT` to that full 40-character commit and `ONTO_ARCHIVE_SHA256` to the 64 lowercase hex digits for `onto-linux-x86_64.tar.gz`. Set `ONTO_CHECKOUT` to your trusted Onto checkout at that commit and render the [workflow template](examples/github/policy-review.yml).

```sh
mkdir -p .github/workflows
sed -e "s/ONTO_ACTION_COMMIT/${ONTO_ACTION_COMMIT:?}/" \
    -e "s/ONTO_ARCHIVE_SHA256/${ONTO_ARCHIVE_SHA256:?}/" \
    "$ONTO_CHECKOUT/examples/github/policy-review.yml" > .github/workflows/onto-policy.yml
```

Review the pins before committing. Change `project` for a nested ontology. The action defaults to the pull request base and head commits. Both must exist locally. To compare other revisions supply full `base` and `candidate` SHAs. The job summary distinguishes review required from comparison unavailable. Completed comparisons export `expand`, `reduce` and `uncertain` counts.

Start with a non-required check. Protect the workflow and decide how your team reviews intentional expansions before requiring it. Keep permissions read-only and never provide secrets or run candidate scripts in this job. The check has no approval override. Keep connected diagnostics out of pull request workflows.

## Inspect a shared project

On a trusted operator host, set `ONTO_DIR` to the project and `DATABASE_URL` to a read-only edit database connection with SELECT on `onto_approvals` and `onto_audit`.

```sh
onto inspect refunds north --output review.html
```

Use your dataset and assigned tenant. Open the owner-only file locally. It shows grants from the local YAML, the newest 100 entries in each review and unsettled queue, and the latest 100 audit events. The policy digest identifies the file inspected. The running service can have a different revision. The report excludes record values, reasons and identities. Treat it as sensitive. Regenerate to a new path to refresh. Use the authenticated CLI for decisions.

## Shared MCP service

For a Linux x86-64 example with private health probes, PostgreSQL and an HTTPS proxy, see the [Compose runbook](deploy/README.md).

Use one Onto instance behind an HTTPS reverse proxy on a trusted host. Give
agents access only to the HTTPS endpoint. Keep the shell, databases, files
and process environment private. Shared edits use record versions to prevent
silent overwrites and retry keys to prevent duplicate corrections.

1. Copy the [sales example](docs/specs/security.md#configuration-contract) into
   `ontology.yaml`. Set the public resource URL ending in `/mcp`, issuer,
   introspection endpoint and assignments. Each subject and client pair
   gets one tenant and purpose. Keep the dataset ID stable across restarts.
2. Give every source a private text `tenant_key`. Keys must be unique within
   a tenant. Map composite PostgreSQL keys manually. To restrict orders to
   their owner, add `filters: { Order: { owner_id: subject } }` under the purpose.
   Keep both scope columns out of `properties`. Filters apply independently
   to each source before links, SQL and edits. Review derived output grants
   and tag sensitive columns on each derived object.
3. Supply read-only source credentials and a separate PostgreSQL edit database
   with a distinct database name. For TCP, append
   `?sslmode=verify-full&sslrootcert=/path/to/ca.pem` to each database URL.
   Local Unix sockets are also supported. The edit role needs a private schema
   where it can create tables, indexes, a function and triggers at startup.
4. Set the OAuth credentials below and run `onto serve` from the project
   directory. Forward `/mcp` and `/.well-known/oauth-protected-resource/mcp`
   to the loopback listener. Preserve Authorization, Origin and Mcp-Session-Id
   headers in transit. Disable caching and logging of tokens and bodies.

Connect a Streamable HTTP MCP client to the public resource. Onto accepts JSON
POST requests and DELETE for session termination. It checks each bearer token
by HTTPS introspection using HTTP Basic client authentication. The response must
include `active: true`, matching `iss` and `aud`, a future `exp`, `sub`, `client_id`
and the `onto:use` scope. Reinitialize after an hour or a policy reload.

Replace the YAML atomically and send `kill -HUP <pid>`. Onto pauses admissions,
drains active requests and invalidates sessions. Wait for `policy activated`
before treating revocation as complete. A failed reload returns HTTP 503
until a corrected reload succeeds. Restart to change environment variables.

Shared projects disable local data commands and stdio MCP. Inspect an edit
with `onto history sales-prod north Order 42`. Shared history uses `onto_edits`
and ignores legacy edits. Never reuse dataset IDs or record keys for unrelated
data. Decisions and identifier access go to `onto_audit`. Edits and their audit
entries commit together. Shared requests skip local audit files and OpenLineage.

### Correct a record over HTTP MCP

Call `get` for the base object and key. Keep the returned text and
`result._meta["onto/recordVersion"]` together. Only editable top-level records
include a version. Read linked objects separately before editing them.

For example, after reading order 42, send these `tools/call` parameters.
Replace the example version with the one you received. Generate a fresh UUID
for the intended change and save the complete arguments before sending.

```json
{
  "name": "act_CorrectAmount",
  "arguments": {
    "key": "42",
    "amount": 125,
    "reason": "Customer confirmed the corrected amount",
    "expected_version": "5b39c63e-dafb-4d19-961a-e386d0704b78",
    "idempotency_key": "db799370-62c8-47f7-bc3f-2d47fe65e86f"
  }
}
```

Read `result.structuredContent.status` or its JSON text equivalent.

| Status | Next step |
|---|---|
| `recorded` | Save the receipt. Replaying the same request returns the same receipt, even after a later edit. |
| `pending` | Tell the user the change awaits review. Save the approval ID and check `approval_status`. |
| `conflict` | Read again, reconsider the change and obtain fresh confirmation. Use a new UUID for a new intent. |
| `idempotency_mismatch` | Stop. The caller already committed different arguments under this key. |
| `unavailable` | Check the target, permissions and proposed values. |

After a timeout, disconnect or HTTP 503, retry with exactly the saved arguments
and bounded backoff. Reinitialize the session if necessary. Never replace the
version or retry key automatically. If still uncertain, give the operator the
`Onto-Request-Id` response header or receipt. An operator can run
`onto audit sales-prod north <request-id-or-receipt-or-approval-id>` to look up a decision
or trace all successful replays. Scoped history hides reasons and identifier
values. The restricted edit database retains the original inputs.

### Review shared corrections

For a high-value change, add this block inside the action in the
[shared example](docs/specs/security.md#configuration-contract). Amounts here are USD cents.

```yaml
    approval:
      when: "amount > 50000"
      purpose: finance
      expires_in_seconds: 86400
```

Add a `finance` purpose with `reads: [Order.id, Order.amount]` and assign a
separate reviewer in the same tenant. See the [complete example](docs/specs/approvals.md#configure-one-approval-rule).
Both purposes must be able to read the key and changed fields without justification.
Every action writing the same field must use the same approval rule. Use
`when: "true"` to require review for every change.

Agents can call `preview_CorrectAmount` with the action arguments except
`idempotency_key` to see the typed change and whether review is required.
Submission checks the rules again. A pending submission leaves the record,
version and totals unchanged. Retrying it always returns the original pending
response. Call `approval_status` with just `approval_id` for the current outcome.
Only `recorded` means the edit committed. Stop on `rejected`, `expired` or `stale`.
Read again and seek fresh confirmation before proposing another edit.

Forward POST `/approvals` on the same HTTPS origin. Issue short-lived tokens for
the configured MCP audience with both `onto:use` and `onto:review` only to
individual human reviewers using an interactive client. Keep review scope away
from autonomous clients, unattended flows and shared accounts. The same subject
cannot review their own submission, even through a different client.

Run these commands from any directory. Replace `reviewer-token` with the
command that prints a fresh bearer token from your identity provider.

```sh
export ONTO_SERVER=https://onto.example.com
reviewer-token | onto approvals list
reviewer-token | onto approvals show "$id"
reviewer-token | onto approvals approve "$id"
# To decline instead
reviewer-token | onto approvals reject "$id"
```

Check the displayed change and reason, then type the decision and ID at the
terminal prompt. Treat the reason as untrusted text. Approval commits the edit
immediately. If the reply is lost, repeat the same decision with the same ID.
Use `onto audit sales-prod north "$id"` for the redacted decision trail.

### Refund a Stripe test charge

In v0.6.0 a shared action can send a USD refund to a Stripe sandbox. Start
with the [sandbox project and request example](docs/specs/execution.md#configure-a-sandbox).
Keep the source read-only. Onto records the provider decision separately from
local edits.

1. Drain old writers and back up the edit database. Start one upgraded instance
   to migrate existing approvals. Projects without refund actions need no
   provider credentials.
2. Use one dedicated Stripe sandbox. Set `ONTO_STRIPE_TEST_KEY` on the server
   with access to read charges and list, retrieve, create and cancel test
   refunds. Keep credentials out of YAML and agent sessions.
   Leave the account unchanged while a request is outstanding.
3. Set trusted `onto_dataset` and `onto_tenant` metadata on each test charge.
   Mirror the Stripe charge ID, captured cents, lowercase currency and refunded
   cents into the source. The sample uses this PostgreSQL table.

   ```sql
   CREATE TABLE charges (
     tenant_id text NOT NULL, id text PRIMARY KEY,
     amount bigint NOT NULL, currency text NOT NULL, refunded bigint NOT NULL
   );
   ```

4. Read the charge with `get`, preview with `preview_Refund`, then call
   `act_Refund` with a fresh retry key. Specify the requested cents in `amount`
   and use `currency: usd`. Above 50,000 cents, a separate finance reviewer
   must approve. Finance can require review below that threshold too.
5. Keep the returned `approval_id` and check `approval_status`. **Only
   `refunded` confirms a refund.** Refresh the source from Stripe before
   requesting another partial refund. Use `onto audit refunds north "$id"`
   to trace the request and provider reference.

If a reply is lost, retry the identical request. Never substitute a new key.
Finance can inspect outstanding requests using the same reviewer credentials
and terminal as for shared edits.

```sh
reviewer-token | onto approvals unsettled
reviewer-token | onto approvals show "$id"
reviewer-token | onto approvals reconcile "$id"
```

Reconciliation can send the original request again after a complete negative
lookup, subject to current authorization, the original deadline and a 23-hour
retry limit. An incomplete search, including a charge with more than 100
refunds, requires operator investigation. There is no background polling.
Leave uncertain requests reserved and investigate in the sandbox before
taking further action.

For a refund in `requires_action`, finance can run
`reviewer-token | onto approvals cancel "$id"` and confirm the ID. A completed
refund cannot be reversed by this command. Treat `failed`, `canceled`,
`rejected`, `expired` and `stale` as stop conditions.

### Upgrade a shared service from v0.4.0

Drain the service, back up the edit database and stop old writers. Start one
upgraded instance with schema alteration privileges. Migration preserves existing
versions, edits and retry keys. Upgrade agents to handle `pending` before enabling
review. Protect the proposal table like the edit log. It contains reasons and values.

Each instance needs its own edit database. Changing any byte of `ontology.yaml`,
including formatting, invalidates pending proposals on activation. An identical
reload or restart preserves them. Keep source records stable during the final
check and commit because external sources cannot join the edit transaction.

### Upgrade a shared service from v0.3.0

Drain and stop the old service and back up the edit database. Upgrade clients
to preserve MCP metadata and send both UUIDs in lowercase hyphenated form.
Older shared action requests receive HTTP 400. Reserve `expected_version` and
`idempotency_key` in shared actions and grant each action purpose read access
to its target key. Identifier keys still require a justified read.

Start one upgraded instance with schema alteration privileges. Startup migrates
the edit store transactionally. Existing edits keep their order and acquire
versions on first authorized read. Pre-upgrade requests have no retry bindings.
Keep old writers offline and reconcile new edits before restoring any backup.

Versions track Onto corrections and confirmed sandbox refunds. Keep source records stable during execution.
See the [shared edit specification](docs/specs/edits.md) for the transaction and recovery rules.

## Configuration

| Variable | Purpose |
|---|---|
| `<ALIAS>_DATABASE_URL` | PostgreSQL source connection, for example `CRM_DATABASE_URL` |
| `DATABASE_URL` | PostgreSQL edit log, required for shared projects |
| `ONTO_STRIPE_TEST_KEY` | Server-only Stripe test key for sandbox refund actions |
| `ONTO_SERVER`, `ONTO_SERVER_CA` | HTTPS origin for the reviewer CLI and optional private CA PEM file |
| `ONTO_LISTEN` | Numeric loopback address, default `127.0.0.1:0` locally or `127.0.0.1:8080` for shared HTTP |
| `ONTO_LOCAL_TOKEN` | Client only. Load from the private file printed by `serve --local` |
| `ONTO_OAUTH_CLIENT_ID`, `ONTO_OAUTH_CLIENT_SECRET` | Service credentials for token introspection |
| `ONTO_OAUTH_CA` | Optional PEM bundle to replace the default introspection trust roots |
| `ONTO_DIR` | folder holding `ontology.yaml`; relative sources resolve from here (default: current directory) |
| `OPENLINEAGE_URL` | send lineage events to `$OPENLINEAGE_URL/api/v1/lineage` (http only) |
| `AWS_*` | S3 access, see above |

Successful local queries and gets append one entry per identifier field evaluated to `audit.log`
in the ontology folder, including identifiers used in filters and linked objects.

## Release checks

`python3 tests/shared.py target/debug/onto` runs the two-tenant HTTP suite
with a temporary HTTPS issuer, a local Stripe API fixture and a PostgreSQL cluster.
It requires no Stripe account or network access outside loopback. Put OpenSSL 3 and
PostgreSQL server tools on PATH and run as a non-root user.

`python3 tests/release.py target/debug/onto` exercises the CLI and real stdio MCP
sessions in temporary directories. Add `--postgres` with PostgreSQL server tools
on PATH to check edits, source discovery and file joins in a private cluster.
Verify a downloaded archive with `shasum -a 256 -c <archive>.sha256`.

### Publishing a release

GitHub Actions runs three workflows. Only Release can publish.

| Workflow | Trigger | What it does |
|---|---|---|
| [CI](.github/workflows/ci.yml) | Branch pushes, pull requests, manual dispatch and release fallback | Runs Clippy, Rust and policy tests, CLI and MCP integration suites, and release automation tests on Linux. |
| [Build](.github/workflows/build.yml) | After CI tests pass on `main`, manual dispatch or release fallback | Builds and tests Linux x86-64 and macOS arm64 archives with separate dependency caches and SHA-256 checksums. |
| [Release](.github/workflows/release.yml) | Version tags | Reuses verified Build artifacts, publishes GitHub assets and updates Homebrew. |

1. Merge the version change in `Cargo.toml` and `Cargo.lock` into `main`.
2. Wait for a green **CI** run including both **Build** jobs for that commit. Push an
   annotated stable tag matching the package version, for example
   `git tag -a v0.6.0 <commit> -m "Onto v0.6.0"` followed by `git push origin v0.6.0`.
   **Pushing the tag publishes publicly and updates Homebrew.**
3. Check the GitHub release and the `homebrew` job. The workflow verifies both
   archive checksums and all four uploaded digests before publishing. It then
   updates the [tap](https://github.com/datashaman/homebrew-tap) from the
   published digests. Rerun failed jobs to resume an interrupted upload or tap
   update. Investigate any digest mismatch before retrying.

Tags must point to a commit on `main`. Release waits for the matching push CI
run, including both platform builds. If that run fails, times out or is
cancelled, Release stops. Resolve the failure and rerun CI successfully before
retrying Release. If no matching run exists or its artifacts are missing or
expired, Release runs CI on the tag before rebuilding both platforms.

The `homebrew` GitHub environment allows `v*` tags only. Its
`HOMEBREW_DEPLOY_KEY` secret holds the private half of a write deploy key
dedicated to `datashaman/homebrew-tap`. Restrict who can push release tags.
To revoke tap access, remove that deploy key from the tap and delete the
environment secret.

Run `actionlint` and `python3 -m unittest discover -s tests -p release_workflow.py`
to check release automation locally with Python 3.11 or newer.

## Rust tests

With a scratch PostgreSQL server running, for example
`docker run -d --name onto-db -e POSTGRES_USER=onto -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1:54329:5432 postgres:16-alpine`, run

```sh
createdb -h 127.0.0.1 -p 54329 -U onto onto_test   # once
TEST_DATABASE_URL=postgres://onto@127.0.0.1:54329/onto_test cargo test
```

Tests write real edits. They check that `TEST_DATABASE_URL` connects to a dedicated database
named `onto_test` before setting up the schema. If `DATABASE_URL` is set, it must use a different
database name, even on another server.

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

## License

[MIT](LICENSE)
