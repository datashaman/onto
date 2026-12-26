# Use your own data

An Onto project is a directory containing `ontology.yaml` and, optionally, policy tests in `onto.tests.yaml`.
Run commands from that directory or set `ONTO_DIR` to its absolute path.
If you already have an ontology, skip discovery and [check its permissions](#verify-and-inspect).

For local files start with `onto init --guided ./data`. For scripts use
[`onto init ./data`](#discover-files) to start with no grants. For APIs,
see [REST collections](#read-rest-collections).

## Trace an agent investigation

A run groups the MCP calls an agent chooses to record. It gives you a timeline
of attempts and outcomes alongside the agent's stated objective and conclusion.
Anyone who can read the journal can see both statements. Keep names, keys,
identifiers and other sensitive data out of them.

Start `onto mcp listing-maintenance` in the [listings example](../examples/listings/README.md).
Ask your agent to check how many listings have a price, then record its conclusion.
The agent makes the following [tool calls](mcp-tools.md#activity-runs), replacing
`RUN` with the returned `run_id` and filling in the observed count.

```json
{"name":"start_run","arguments":{"objective":"Check listing price coverage"}}
{"name":"query","arguments":{"run_id":"RUN","sql":"SELECT COUNT(price) AS priced, COUNT(*) AS total FROM listing","format":"json"}}
{"name":"complete_run","arguments":{"run_id":"RUN","status":"completed","conclusion":"Found X priced listings out of Y."}}
```

From the same project and operating system account, inspect the journal.

```sh
onto runs --purpose listing-maintenance list
onto runs --purpose listing-maintenance show RUN
onto runs --purpose listing-maintenance events RUN
onto runs --purpose listing-maintenance export RUN --format json > investigation.json
```

Or open **Activity runs** in the local Explorer for that purpose. Choose a
run and expand an operation for its timestamps and references. Refresh the
list to see new activity. The query above returns one aggregate row. Its
event reports one row and the listing object. The counts in the conclusion
are the caller's claims. To verify them, repeat the query on the same data.

### Interpret a run

- Each admitted call has a `started` event. Pair it with the same `attempt`
  in a later `returned` or `error` event. A returned response can still report
  a conflict, rejection or pending review. Use the business status and receipt.
- For shared approvals, pass the same run ID to `approval_status` to capture
  the decision. Reviewers' separate actions remain in the shared audit log.
  Use `onto audit` with the request, approval or receipt ID for investigation.
- A start without an outcome means the outcome is unknown. A disconnect,
  timeout or interrupted write can leave this gap. Check history or receipts
  before retrying. A run can be closed while an admitted operation finishes.
- A client that disappears leaves an active run. Resume it or close it with
  `complete_run` and status `interrupted` or `abandoned`. Closing a run
  neither cancels work nor undoes changes.
- Calls without a run ID and requests rejected before admission are outside
  the timeline. A run never grants access or replaces mandatory auditing.

Runs live in the edit database. Setup adds `onto_runs` and `onto_run_events`
automatically. Back up both with the edit store and protect exported files.
Events retain operation names, times, statuses and available metadata such as
object names, result counts and receipt IDs. They omit SQL, record values,
keys, arguments, justifications and raw error messages. No automatic expiry
is applied. Start a fresh run when the journal reaches 2,000 events.

## Guided setup

### Local files

Start in an empty project directory. If you already have a `data` folder,
skip the first two commands.

```sh
mkdir data
printf 'id,name,phone\n001,Ana,5550101\n002,Ion,5550102\n' > data/Customer.csv
unset ONTO_DIR DATABASE_URL
onto init --help
onto init --guided ./data
```

Choose Customer, confirm `id` as the permanent key and select only `id`
and `name`. Review the denied phone field and save. When the tests pass,
choose `y` and paste the token from the private file named in the terminal.
Search for Ana, open **001** and choose **Back**. In another terminal in
the project directory, run `onto explain local Customer.phone` to verify
denial. Stop with Ctrl-C. Reopen with `onto serve --local local`.

The guide lists [supported files and part directories](reference.md#sources)
before scanning selected datasets in full. Confirm a unique, nonblank text
or integer key that will survive reordering and edits. If none exists,
choose a different dataset or add a durable key and rerun. A local file
project needs a key even for read-only use. Include the key in the grant
to open records unless it requires justification.

Enter `q` to cancel before saving. Saving creates `ontology.yaml` and
`onto.tests.yaml`, updates ignore rules and grants no actions. Pressing
Enter at field selection grants nothing for that object. To change the
grants later, [edit the policy and tests](#grant-read-access).

### Spreadsheets and databases

In a terminal, start in a fresh project directory. Choose one command.
For a private Sheet, [sign in first](#sign-in-to-google-sheets). Quote the link.
It can remain in shell history, so use the alias form on shared machines.

```sh
onto init 'https://docs.google.com/spreadsheets/d/<document-id>/edit?gid=0#gid=0'
onto init --guided sheets://sales
onto init --guided ./operations.xlsx
onto init --guided sqlite://./business.db
onto init --guided postgres://crm --schema sales
onto init --guided mysql://shop --schema sales
onto init --guided mariadb://shop --schema sales
```

A link with a tab ID selects only that visible tab. Otherwise choose worksheets
or tables by number, separated by commas. Review the selection. Enter `q` to
cancel before saving. Database tables use their existing primary keys.

- **Preview a spreadsheet.** Press Enter at the key prompt. Choose at least
  one field per tab. The whole selection becomes a temporary read-only preview.
  Possible identifiers are excluded. The browser receives all selected values
  at once, up to the configured result limits (1,000 rows and 1 MiB by default).
  Rerun to refresh. No project, MCP endpoint, edit store or record links are created.
- **Save a project.** Confirm a permanent key for every worksheet. A priority
  or title can change even if it is unique today. Select explicit reads for
  `local` or press Enter to deny all. Review identifier warnings, links and
  denied fields. Saving creates `ontology.yaml` and `onto.tests.yaml`, updates
  ignore rules and runs the policy tests. No actions are granted.

At the Explorer prompt choose `y` to open a browser or `manual` to print the
link. Paste the token from the private file shown in the terminal. Stop with
Ctrl-C. Declining launch ends a preview or leaves a saved project on disk.

A pasted link uses the alias `sheets` unless you choose another after a conflict.
The ID stays in memory. Before reopening a saved project in another shell,
copy the ID between `/d/` and `/edit` and set
`export SHEETS_SPREADSHEET_ID='<document-id>'`, substituting your uppercase
alias for `SHEETS`. Keep the alias tied to that document. For scripts use
the non-interactive discovery commands below.

## Discover files

Start in an empty directory. For a standalone example, create
a small CSV file and inspect the generated permissions.

```sh
mkdir data
printf 'id,name,phone\n001,Ana,5550101\n002,Ion,5550102\n' > data/Customer.csv
onto init ./data
onto test
onto explain local Customer.phone
```

## Grant read access

Under `purposes.local` in `ontology.yaml`, list the fields you want to expose as
`Object.field`. Use the exact names generated for your data. In `onto.tests.yaml`,
check that intended reads succeed and sensitive fields remain denied.

For the CSV above, replace `reads: []` with `reads: [Customer.id, Customer.name]`.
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

Local CSV queries validate the entire file before streaming batches, even with a LIMIT.
The server charges each CSV source for the larger of its estimated peak record
and decoded batch sizes. A file can exceed the memory budget if its working
set fits. Very wide records and large batches can still exceed the limit.
Discovery streams batches and rechecks large candidate keys using a sort that can
spill to temporary disk. Keep sources stable during discovery. It treats each file or part folder as one object. It checks integer and
text columns across all rows and prefers a unique, nonblank `id` or `*_id`.
Resolve ambiguous keys with `onto init ./data Customer=id Order=order_id`.
Unresolved objects are skipped. If the first pass already saved a project,
rerun scripted discovery from the same directory with a new draft name.

```sh
onto init --draft retry ./data Customer=id Order=order_id
diff -u ontology.yaml ontology.retry.yaml
```

The draft contains the full discovery result with no grants. Copy only the
reviewed objects into `ontology.yaml` and adapt cases from `onto.tests.retry.yaml`
to your existing purposes. Check wildcard grants before adding fields. Run
`onto test` after merging. Drafts never replace files, activate changes or
update `.gitignore`. Use a different plain name for another attempt.
The same prefix works with scripted spreadsheet, REST and database discovery.
Init never replaces an ontology or an existing test suite. Review suggested links and sensitive fields
before adding grants. Detection is incomplete. New columns stay unpublished.

## Monitor source freshness

Add a rule to a source object in a trusted local project. This inventory
feed should receive an update every two hours. A check older than 15 minutes
means the monitor is overdue.

```yaml
objects:
  inventory:
    source: inventory.csv
    key: sku
    properties: {sku: {}, available: {}, updated_at: {}}
    freshness: {field: updated_at, max_age: 2h, check_every: 15m}
```

Use positive whole durations in seconds, minutes, hours or days (`s`, `m`,
`h`, `d`). Choose a direct property without identifier protection or actions.
Use RFC 3339 text with an offset, such as `2026-12-23T10:00:00Z`, or a native
timestamp whose timezone survives the read. Nulls are ignored. An empty or
all-null feed, any invalid value or any future time makes freshness unknown.
**One recent row can make the feed fresh.** Check individual records separately
when every row matters. Corrections and file modification times do not count.

```sh
onto status                         # saved checks only, even during outages
onto status --refresh --json --check # read sources and publish a complete report
onto status --check                 # detect stale data or missed checks offline
```

A live check verifies connectivity, declared columns, types and keys even
without a rule. Those objects show unconfigured data and monitor states.
An overdue observation shows historical source health and unknown freshness.
With `--check`, exit 1 means a source failed, evidence is missing or a rule
is unhealthy. Exit 0 means all checks passed or a report was produced without
`--check`. Exit 2 means the command failed, for example due to invalid
configuration, a competing refresh or a storage error. Rerun with `--refresh`
after fixing the problem. Only one writer can publish at a time.

Explorer and local MCP `describe` show warnings only for monitored objects
when the purpose can read all rows, the key and the timestamp without
justification, and neither field has historical corrections. **Refresh status**
rereads saved checks without reloading records. Fetch records separately.
Warnings do not block queries or actions. See the
[inventory walkthrough](specs/source-freshness.md#1-walkthrough).

### Schedule checks

Run as the same OS user as Explorer. Use absolute paths, supply credentials
outside the command and allow time for checks to finish before `check_every`.
Onto does not schedule jobs or prompt for login during refresh. For Sheets,
provide an unlocked credential store or a short-lived access token. Send
nonzero exits to your job monitor and run a separate offline check to catch
a stopped scheduler. A five-minute cron entry works for the example above.

```cron
*/5 * * * * ONTO_DIR=/srv/inventory /usr/local/bin/onto status --refresh --json --check
```

For a systemd user timer, save `onto-status.service` and `onto-status.timer`
in `~/.config/systemd/user/`.

```ini
# onto-status.service
[Service]
Type=oneshot
WorkingDirectory=/srv/inventory
ExecStart=/usr/local/bin/onto status --refresh --json --check
```

```ini
# onto-status.timer
[Timer]
OnStartupSec=1min
OnUnitActiveSec=5min

[Install]
WantedBy=timers.target
```

Run `systemctl --user daemon-reload` and `systemctl --user enable --now onto-status.timer`.
The user manager must remain active between logins.

Keep logs and `.onto/status.json` private and out of Git. Expiry times can
reveal update times. Moving a project, changing its YAML or changing an
alias can invalidate evidence. Supply the same alias settings to readers.
Refresh after replacing a source behind an unchanged address because Onto
may be unable to detect the replacement.

## Check data quality

A feed can be fresh and still contain the wrong prices. In a trusted local
project, add `quality` to a source object. This example checks every listing
and compares the delivery to one you approve.

```yaml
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
```

1. Run `onto status --refresh --check`. Inspect the rule counts and metrics
   against a delivery you trust. The first check exits 1 when comparisons
   have no baseline. Rules alone need no baseline.
2. Copy the promotion command from the report, for example
   `onto status --promote Listing --observation YOUR_OBSERVATION_ID`.
   This approves the saved measurements for that object without opening
   sources. A newer refresh, expired check or previous promotion invalidates
   the ID. If approval fails, review the latest report again.
3. Run `onto status --check` and [schedule refreshes](#schedule-checks).
   **Rule violations, missing evidence and overdue checks exit 1.**
   Unusual changes alone exit 0. Monitor `warn` entries in
   `objects[].quality.anomalies` with `--json`. Projects with quality checks
   use report version 2. Other projects retain version 1.
4. Investigate changes upstream. A scheduled refresh never promotes a
   delivery. To accept a lasting change, review the new figures and
   explicitly promote again. Promotion requires passing rules, complete
   measurements and fresh data if freshness is configured.

Use separate names for each check. A required value cannot be null or
blank. Other field rules skip missing values. Bounds are inclusive. Use
`{field: reference, unique: true}` to count every row in a duplicate group,
`{link: agent, exists: true}` to check a declared link, or
`{assert: 'sale_price <= list_price'}` for a boolean row expression.
False and null both violate an assertion. Use arithmetic, comparisons,
boolean operators and null tests on declared fields. Functions and
subqueries are rejected. CSV columns are text. Use a numeric source for
price bounds and medians.

Changes must exceed the configured limit to warn. Missing rates use
percentage points. Any movement away from zero warns for relative checks.
Category comparisons count new distinct text values, with a maximum of
1,000 distinct values per check. An empty feed has no median or missing
rate. Incomplete evidence is unknown. Exact medians and uniqueness checks
use memory proportional to the input and share the query memory limit.

Checks use upstream values before corrections. Local Explorer and MCP
`describe` show only the verdict and check time when all involved rows,
keys and fields are readable without justification or corrections.
Refresh status to reload the saved result. Checks are advisory by default. In assisted Author, select the object's quality context explicitly
to share checks and assertions with the model.

Protect `.onto/status.json` and, for category checks, `.onto/quality.key`.
Back them up together. Changed configuration or source identity requires
a fresh review. Losing the key invalidates the affected comparisons.
If state is damaged, restore it or move it aside and review a new baseline.
See the [worked example](specs/data-quality.md#1-walkthrough).

## Check for schema drift

Run these commands only in a trusted local project. They use configured
credentials and can read every source, including unpublished columns. Keep
reports and baselines private. They contain field names and dependencies.
A baseline contains schema metadata only. It cannot restore data.

```sh
onto drift                            # compare live sources with ontology.yaml
onto drift --baseline schema.json     # capture once while the project is healthy
onto drift --from schema.json --check
```

Without a baseline, **unmapped** means a field is outside the ontology.
With a baseline, **added** means the field appeared since capture. Neither
publishes the field, even under a wildcard grant. The scan checks source keys
and declared types before corrections. It cannot tell whether a field still
means the same thing. Sparse JSON and HTTP records can omit a field entirely.
An unobserved field needs review and cannot be matched as a rename.

For a suspected rename, confirm the meaning with the source owner, then run
`onto drift --from schema.json --review` in a terminal. Author shows the
affected links, grants and potential dependencies. Approve each replacement
grant and accept the rename. Review the YAML and access changes before
download. Author checks live sources again and refuses stale or invalid
drafts. The existing `onto author` command stays offline.

A rename changes the public property name. Update external queries and policy
tests. For keys, corrections, actions or SQL dependencies, inspect the listed
consumers and plan a manual migration. Restore the old source contract if
necessary. Never edit the correction log to make a check pass.

1. Test the downloaded YAML in a trusted copy with `onto doctor --connect`
   and `onto test`. Review `onto diff --from <old.yaml> --check` for new grants.
2. After approving the deployment, capture `onto drift --baseline schema.next.json`.
   Compare both baselines and replace the old one explicitly. The previous
   baseline continues to flag a removed published field even after YAML repair.
3. For rollback, restore compatible sources, YAML and the matching baseline
   together. Replacing a baseline alone only changes what subsequent scans see.

In trusted CI, use `onto drift --from schema.json --json --check`. Never expose
live credentials to pull requests from untrusted branches. Exit 0 means no
blocking findings, 1 means breaking changes or review required, and 2 means
an error with no report. Without `--check`, completed comparisons exit 0.
Baseline paths are relative to the calling directory even with `ONTO_DIR`.
See the [SQLite walkthrough](specs/schema-drift.md#1-walkthrough).

## Reconcile records across sources

Use a reconciliation view when several systems describe the same entity
under different IDs. For links such as many orders belonging to one buyer,
use [relationship discovery](#discover-relationships). For a changed source
under an existing correction, [review source changes](#review-source-changes).

Start with the [three-source customer walkthrough](specs/cross-source-reconciliation.md#1-walkthrough).
The example adds this top-level section to a local project.

```yaml
reconciliation:
  Customer:
    sources: [CRM, Billing, Contacts]
    match:
      - {fields: [email], normalize: [trim, lowercase]}
      - {fields: [phone], normalize: [digits]}
    fields: [name, email, phone, balance]
    prefer: {name: CRM, balance: Billing}
    reviewers: [steward]
```

The first source anchors the group. Every candidate must match that anchor
directly on at least one rule. Within a rule all fields must match. Use
same-named text or integer properties with compatible types. Transforms
apply to text in order. `digits` retains ASCII digits including leading
zeroes. Missing and blank values never match. A shared phone can identify
several candidates. Onto never confirms a candidate by itself.

Give the steward unconditional read grants on `Customer.*` and the input
keys, matching fields and contributing properties. Consumers must have an
explicit `Customer.id` or `Customer.*` grant and read access to all source
keys and matching fields. Each published field also requires its own grant
and access to every possible contributor. A global wildcard alone cannot
expose a new view. Keep protected identifiers outside these checks.

```sh
onto reconcile steward Customer
onto reconcile steward Customer --review
onto serve --local steward
```

1. In Explorer select **Customer → Reconcile records**. Compare original
   values and the evidence for each match. Select at most one record from
   each source. Enter a reason, preview and confirm. Reject a false match
   separately. Unmatched rows remain available through their source.
2. Inspect **Field conflicts**. Agreement uses the first original value.
   A populated preferred source resolves a disagreement unless overridden.
   Otherwise the field is null until a reviewer chooses a contributor.
   Preview and confirm each choice. Use **Decision history** to reverse the
   latest eligible decision for the anchor. Detach a member before moving
   it to another group.
3. Query the read-only view and open a record to inspect field sources.
   MCP clients can call `reconcile_provenance` with `view`, `id` and `field`.
   Decisions are available only in the terminal and authenticated local
   Explorer. They never edit source records.

```sh
onto query support "SELECT id, name FROM customer"
onto get steward Customer CUSTOMER_ID
onto reconcile steward Customer --history CUSTOMER_ID
onto reconcile steward Customer --history-pair C2 Contacts S6
onto reconcile steward Customer --json --check
```

The last command exits 1 for pending, ambiguous, unmatched or invalidated
records or unresolved fields. Exit 2 means the scan could not complete.
JSON reports contain private source values. Protect their destination.

The scan uses current records including corrections. Changing a matching
value can withhold the entire confirmed group. Recheck the group and
detach or reconfirm affected members. Changing a compared field can reopen
a choice. Keep source keys stable. A reused key with identical evidence
may be indistinguishable from its previous owner. Preview expires after
two minutes. If confirmation loses its reply, inspect history before retrying.

The SQLite or PostgreSQL edit store holds append-only decisions scoped to
the project directory and view name. Back it up with the project. Moving
the directory or renaming the view changes that scope. Virtual rows are
excluded from snapshots and historical queries. Do not target them with
actions or derived SQL. Edit definitions in YAML. Review policy changes
with `onto diff` before deploying.

Scans use complete deliveries. Participating HTTP collections bypass the
response cache. The total input rows and matching rule hits each default
to a limit of 1,000 (`ONTO_MAX_RESULT_ROWS`). Review reports also respect
`ONTO_MAX_RESULT_BYTES`. Narrow the project or raise limits deliberately.
An unavailable view never publishes a partial group.

## Discover relationships

Run this command in a trusted local project with at least two configured
source objects. It connects to sources with your configured credentials
and opens the edit store to include current corrections. Omit the purpose
only when the project has exactly one.

```sh
onto discover --links local
```

For example, two orders can both refer to one buyer.

```text
orders.buyer_id → buyers.id
  text → text · 2 of 2 references matched (100.0%) · 0 unmatched · 0 null · distinct references 1 · distinct target keys 2
  Review · name matches buyer + id · only 1 distinct matching reference
```

The scan compares non-key fields to keys on other objects. Both keys and
the joining field must be readable without justification. It skips derived
SQL objects and existing relationships. Exact text matches preserve leading
zeroes. Integers match integers. Null references are counted separately.
An unmatched reference means the scan found no visible target. Sources can
change between reads.

- **High** requires a matching name, at least ten distinct matching values,
  at least 99% coverage and no competing destination.
- **Review** flags a name match with weaker evidence or competing targets.
- **Review · values only** requires ten distinct matches and full coverage.
  Unrelated sequences can overlap even at 100%. Check the business meaning.

The CLI reports counts without sample values. In a terminal choose **Yes**
to open [Author](#edit-the-ontology-visually). Its private token grants access
to the **full project configuration**. Review each suggestion, edit the link
name if needed and choose **Accept** or **Dismiss**. Dismissals last only
for this draft. Accept adds a link to the draft without changing grants.
Check navigation for every purpose in **Review & export** before downloading.
Changes to sources, properties or permissions invalidate the evidence.

Redirect output for a report without the editor. A complete scan with no
suggestions succeeds. An incomplete scan fails without a partial report.
Choose a narrower purpose if you exceed 1,000 compatible field pairs or
the configured query limits. For a worked example, follow the
[Excel and SQLite walkthrough](specs/relationship-discovery.md#1-walkthrough).

## Describe an ontology in plain language

Start with an existing project or use `onto init` to discover its schema.
For a blank draft in a directory without `ontology.yaml`, add `--new`.
Configure an OpenAI-compatible chat completions server with JSON object
output in the operator's environment. Replace the example address and model with your own.

```sh
export ONTO_AUTHOR_BASE_URL=http://127.0.0.1:8080/v1
export ONTO_AUTHOR_MODEL=local-model
onto author --assist
```

Use HTTPS for remote servers. Supply `ONTO_AUTHOR_API_KEY` through your
secret manager if needed. The process sends it only to the configured
provider. Keep it out of YAML and prompts. Author appends `/chat/completions`
if needed. Redirects and automatic retries are disabled. For slower models,
set `ONTO_QUERY_TIMEOUT_MS` up to 120000 before launching.

1. Open the printed address and enter the private operator token. In
   **Local source bindings and private settings**, associate a short name
   with a file or connector, for example `{"orders":"orders.csv"}`. The
   model receives the name. Enter private identities, tenant keys, filters,
   shared security and execution choices in the local JSON editor. Choose
   shared mode explicitly for a new shared project.
2. Describe your goal. For example, “Use orders with columns id, total and
   updated_at. The key is id. Let dispatch read id and total. Check for
   updates within two hours with checks due every fifteen minutes.”
3. Choose the schema to include. SQL, action rules and approval expressions
   require explicit selection, including when revising a proposal. Select
   **Preview messages** and inspect the entire conversation. **Send** makes
   one request. Hosted providers may retain the text and schema names.
   Keep sensitive values out of the conversation. Clear it to start over.
4. Answer questions or revise the proposal. Check actual permissions in
   **Access preview**. Verify each physical column, rule, derived result and
   inherited grant. Local purposes cannot restrict individual rows. Select
   **Accept into draft** after review or discard the proposal.
5. Use **Review & export** to download the accepted draft. Keep a copy
   before closing the tab. Test it in a trusted project before deployment.
   Configuration checks leave sources, SQL execution and rule behavior
   unverified. A freshness rule requires a [scheduled check](#schedule-checks).

If a small model returns invalid changes, clear the conversation, include
only the relevant schema and ask for one change at a time. In the listings
example, select Listing and Agent. Ask for a dispatch purpose with explicit
reads of `Listing.listing_id`, `Listing.agent_id`, `Agent.agent_id`,
`Agent.name` and `Listing.price`. Accept after checking phone access is
denied. Clear the conversation, include dispatch and request a separate
`SetDispatchPrice` action on Listing, restricted to dispatch and setting
only price with `price > 0` and `price <= 450000`. Check the proposed
rules and grants even when the configuration passes validation.

Plain `onto author` continues to work offline. Assisted sessions can also
review shared projects. The model has no tools or access to source records.
See the [dispatch walkthrough](specs/natural-language-authoring.md#1-walkthrough).

## Edit the ontology visually

From an existing local project run `onto author`. Open the printed Author URL and
paste the token from its private file. This token exposes **the full configuration**,
including SQL, rules and source paths. Keep it private. The editor binds to loopback
and accepts a fresh token each time. It has no MCP endpoint and cannot open shared projects.

1. Choose an object or enter a new name and select **Add object**. Enter a source
   reference or reuse one from the suggestions. CSV is inferred from `.csv`.
   Declare exact column names, choose a key and mark sensitive identifiers.
2. Add a named relationship. Select the joining field under **via** and the target
   under **to**. Follow the target to check the incoming edge.
3. Select a purpose to change grants. Inspect **Access preview** for every affected
   purpose, including those that inherit new fields through wildcards. Removing one
   grant leaves other matching grants in effect.
4. Use **Review & export** to compare YAML and permissions. Download the file outside
   your project. Untouched drafts preserve the original bytes. Changed drafts are
   reformatted and lose comments. Quote ambiguous scalar values before opening.

Each tab keeps a separate draft in memory. Refreshing or disconnecting discards it.
If someone changes the original file, export stops. Keep the draft open while you
reconcile your changes in a new session. Stop the server with Ctrl-C.

Validation runs offline. The access preview counts each capability for each purpose
against `ONTO_MAX_RESULT_ROWS`. In a trusted working copy, review the downloaded YAML in
Git and run `onto doctor --connect` and `onto test` before deploying. Source and key
changes can affect the meaning of existing edits and snapshots. The editor never
writes your project, migrates data or restarts a service. Existing names, derived
objects, actions and rules remain read-only. See the [Visit walkthrough](specs/visual-ontology-authoring.md#1-walkthrough).

### Share and review a proposal

Use plain `onto author` on a local project. Proposal files are unavailable
in assisted sessions and dedicated relationship or drift reviews. They contain
the full draft configuration, including source locations, SQL written inline
and business rules. Share them only with trusted reviewers.

1. Edit the model or grants, then choose **Review & export**. Under
   **Change impact**, inspect permission expansions, reductions and changes
   that need manual review. Follow the listed links and check dependent SQL
   objects, metrics, publication targets and actions.
2. Enter a reason and select **Download proposal**. Send the
   `ontology.proposal.json` file to a reviewer who has the same base revision.
   The file contains the draft, note and a digest of the opening YAML and
   referenced SQL files. It contains no approval or proof of authorship.
3. The reviewer opens **Review & export** and selects **Open proposal**.
   Onto validates the model again and recomputes its impact against the
   opening project. The incoming review appears separately from the current
   draft. **Dismiss proposal** leaves that draft intact.
4. Choose **Use as draft** to replace the in-memory draft. This replaces
   the whole draft, so save unrelated work first. Review it, download
   `ontology.yaml` and use the usual Git review and project tests. Opening a
   proposal never writes project files or activates permissions.

The opening YAML must match byte for byte, including comments. If the base
or referenced SQL changed, reopen Author with the current project and prepare
a new proposal. External SQL contents are not bundled. The note is limited to
2,048 bytes and the generated JSON to 400,000 bytes.

The impact list uses declared links and SQL table references. It includes
potential effects of edited objects even when only one field changed.
Unresolved SQL dependencies need manual inspection. The review cannot
predict changed row counts or detect consumers outside the project.

## Verify and inspect

`onto explain` checks Cedar without opening a dataset. `onto test` checks the
[policy cases](../examples/listings/onto.tests.yaml) without opening the edit log or contacting a
service. Action cases use the types of your supplied fixture values, so quote
CSV strings and include every field the rules need. Outcomes are `allowed`,
`denied`, `requires_justification` and `rule_rejected`. Errors and mismatches
exit nonzero. `onto history <Object> <key>` prints edits in order. Keep history and
explanations with the operator because they can reveal restricted information.

SQLite defaults to `.onto/edits.sqlite` in the ontology directory. Keep `.onto/`
out of version control. Init adds it to `.gitignore`. The file owner can modify local state.
Set `DATABASE_URL` to use PostgreSQL. A connection failure stops the command.
Switching backends does not migrate existing edits.

On first open, Onto builds a table of current corrections from the append-only
history (`current_edits` locally or `onto_current_edits` in shared mode).
Allow time and disk space for this migration before restarting writers. Each
new edit updates the table in the same transaction. Historical reads still use
the original log. Back up and restore the entire store, including triggers.

### Check and rebuild current edits

For scheduled checks and alerts, see the [monitoring runbook](../deploy/README.md#monitor-readiness-and-current-edits).
After restoring a store, run `onto projection check` locally or
`onto projection check DATASET TENANT` for a shared project. This read-only
check compares current edits with the full history in scope and checks for an
active update trigger. It exits nonzero on failure. It does not verify the
authenticity of the log or inspect the trigger body.

For scheduled monitoring, `onto projection check --all-tenants` compares all
stored tenants in the configured shared dataset in one snapshot, including
tenants without active assignments. It prints no tenant names. Investigate
failures with scoped checks. Shared rebuilds always require a dataset and tenant.

If the projection is inconsistent and the log is intact, back up the store,
pause writers and run `onto projection rebuild` with the same scope. This
reinstalls the trigger and replaces the selected rows in one transaction.
Verification must pass before commit. PostgreSQL locks the edit log across
tenants during repair. The trigger is shared, so if it was missing or disabled,
check every affected tenant separately. Initialize a missing shared schema
through service startup before using these commands.

## Compare purposes

From the [listings example](../examples/listings/ontology.yaml) directory, run

```sh
onto compare listing-maintenance agent-outreach
onto compare listing-maintenance agent-outreach --json
```

An asterisk marks a difference. Both purposes can read `Agent.name`. Only
`agent-outreach` can request the phone with a justification. Only
`listing-maintenance` can browse incoming listings and run `CorrectPrice`.
An action grant still requires a valid record, inputs and passing rules.

Each link has three checks. `link_visible` means the joining field and target
key can be named. `forward` means both can be read without justification.
`incoming` also requires ordinary read access to the source key.

The operator command reads one local configuration offline. Keep its output
private because it includes denied fields. JSON contains `left`, `right` and
`rows` sorted by object, kind and name. Field decisions are `allowed`,
`requires_justification` or `denied`. Link and action decisions are booleans.
Action rows include `set`. A completed comparison exits 0 even when access differs.
Invalid inputs and shared projects exit 2. Use `onto diff` to compare revisions.

## Edit a record

Define an action in [the ontology](reference.md#the-ontology) with the fields it can change,
the purposes that can use it and the SQL rules the updated record must pass.
Discovery creates no actions. Review the policy with `onto test` before making changes.

To review a change before saving, run `onto serve --local <purpose>` and
[open the explorer](agents.md#explore-a-local-project). Choose a record and an available action,
enter the new values and a reason, then preview the result. Confirm only after checking the change.

To apply an edit directly, substitute your project values in these commands.
Use a JSON object for the parameters and quote CSV values as strings.

```text
onto get <purpose> <Object> <key>
onto act <purpose> <Action> <key> <params-json> <reason>
onto history <Object> <key>
```

The CLI writes immediately when validation passes. If the response is lost, check history
before repeating the command. The source stays unchanged. See the [worked example](../examples/listings/README.md#confirm-and-record-the-correction).

## Commit several corrections together

Use a batch when a change only makes sense if every correction succeeds.
For example, you can adjust an item and revise its order in the same commit.
Each step names an existing action, a string key and the fields that action sets.
All steps use the same purpose and reason. Onto checks each action's permissions
and row rules, then commits all edits to the edit store together. It leaves the
upstream systems untouched. The rules apply per record, so check any relationship
between the proposed values before submitting.

Try this in a disposable copy of the [listings example](../examples/listings/README.md).
Here the same action applies to two different records.

```sh
steps='[
  {"action":"CorrectPrice","key":"1","params":{"price":125000}},
  {"action":"CorrectPrice","key":"2","params":{"price":145000}}
]'
onto act listing-maintenance --batch "$steps" 'Verified both prices' --preview
onto act listing-maintenance --batch "$steps" 'Verified both prices'
onto history Listing 1
onto history Listing 2
```

The preview validates without saving or reserving records. The write repeats
validation and checks that no target was edited during validation. A missing
record, denied action, failed rule or conflicting edit prevents the whole commit.
Try a negative second price to see the batch fail. Read history before retrying
after a lost response. Local retries can create another edit.

- Supply 2 to 50 distinct object and key pairs. Different object types may use
  the same key. Each record can appear once.
- The local receipt contains a `batch_id` and ordered `edit_ids`. History on
  each member includes the batch ID. Back up `onto_batch_edits` with the store.
- With [recorded versions](#recorded-versions), start from a current, covered
  snapshot. One `batch` event and one version cover the entire group. You can
  inspect either side of the change. To reverse it, submit a new batch with
  the previous values. A single-record undo cannot split the original commit.
- For [agent and shared use](mcp-tools.md#commit-a-batch), use `check_batch`
  and `apply_batch`. Actions configured for approval or external execution
  always follow their individual workflows, even below a review threshold.

## Recorded versions

Tracking is optional. Use one local project per SQLite or PostgreSQL edit store.
All source paths must be relative to the project and point to local CSV, JSON,
Excel or Parquet inputs. Supported part folders and deterministic SQL objects work too.
Shared projects, remote sources, symlinks and paths outside the project are excluded.

Stop upstream writers and use the same Onto version for every writer. Confirm that keys
are unique, stable and never reassigned. Run the following commands in the project directory.

```sh
baseline=$(onto snapshot create)
onto snapshot list
```

Capture reports the source byte count and destination before copying. It holds the
publication lock while it checks the inputs. Independent files cannot be frozen
atomically. Keep them stable throughout capture. The first version includes earlier
corrections. Earlier audit entries remain available through `onto history`, but you
cannot reconstruct earlier sources.

A covered edit receipt includes a version. Use the complete handle with
`get` or `query` to pin every object and link to the same point in history.
Omit `--at` for live data. See the [price correction example](../examples/listings/README.md#compare-and-undo-a-correction).
Historical reads use current permissions. Supply any required justification
before `--at`. A different object definition, incompatible reader, missing copy
or failed integrity check makes replay unavailable. Onto never substitutes live files.

### Compare and undo

Open **Timeline** on a record in the [local explorer](agents.md#explore-a-local-project).
Choose a version to inspect it, follow a link at that version or select **Current**
to return to live data. **Compare** separates source changes from effective changes.
An override can hide a source change. **Trace impact** recomputes readable dependent
objects at both endpoints. Other edits in that interval may contribute to the result.
Comparisons omit fields requiring justification and preserve non-null scalar values as text.

**Undo** is available for the latest eligible correction after the latest snapshot.
Enter a fresh reason, review the proposed restoration and confirm once. This appends
a new correction referencing the original version. The restored value remains an
override and may mask future upstream changes. Nulls and values the action cannot
restore exactly are ineligible. If confirmation loses its reply, inspect operator
history before retrying.

### Review source changes

An Onto correction keeps overriding the source until you release it. After a supplier
update, capture the new files and check which corrections mask a changed value.

```sh
onto snapshot create
onto conflicts local
onto conflicts local Listing 1
```

Use your project's purpose in place of `local`. These commands only inspect reviews.
In the local explorer, open **Review source changes** for the whole project or from
a live record. Compare the previous source, captured source and correction. Choose
an eligible action if several are offered, enter a reason, preview and confirm.

| Decision | Effect now | When the source changes again |
|---|---|---|
| Keep correction | Acknowledge the captured source without another edit | Review the next difference |
| Accept source | Release all earlier overrides for this field | Follow the source automatically |
| Replace correction | Save a new override using the exact text entered | Review the next difference |

**Values match** means the override still exists. Accept to follow future changes.
**Baseline unknown** means the correction predates tracking or was made during
a coverage gap. Only a decision or a new verified correction establishes a baseline.
A return to a known baseline clears the difference without recording a decision.

The key and field must both be readable without justification. A decision requires
an authorized local action that sets only that field. All its rules must pass,
including when accepting a null. Other fields keep their corrections. The source
files stay unchanged. Keep inputs stable during confirmation. If the review is out
of date, capture again. If unavailable, check source keys, project identity, object
definitions and snapshot integrity before proceeding. Never reassign a retired key.

Check `onto history Listing 1` after a lost reply. The decision ID is its recorded
version. The operator history includes the original edit, evidence and reason.
Decisions appear once in `onto events` as `keep`, `accept` or `replace`. Undo cannot
reverse a decision. To override a released value again, make a fresh correction.

Onto v1.1.0 can read its own snapshots, v1.0.0 snapshots and those written by v0.13.0 through v0.29.0. Back up the project and upgrade all readers
and writers together before recording decisions. Older binaries cannot interpret
release entries. Reviews use the same database and snapshot backups as history.

### Coverage and subscriptions

If files or configuration drift, a subsequent live edit can still succeed. A gap
event records the first uncovered edit. Later uncovered events have a cursor but
no version. Stabilize the inputs, check keys and schemas, then run `onto snapshot create`
again. A comparison across a gap reports `complete: false`. Onto can detect a key
that disappeared at a snapshot and later returned. Reuse between observations is
undetectable. Resolve identity or schema changes before capturing again.

```sh
onto events
onto events --after "$baseline" --follow
```

Keep this feed with the operator. It emits one JSON object per committed position,
in order, including object and action names when applicable. Without `--follow` it
stops at the head observed on entry. Checkpoint `cursor` only after processing a
complete line. Resume strictly after that cursor and deduplicate by `event_id`.
OpenLineage delivery is independent.

### Back up and restore

For v0.29.0 projects, follow the [v1 migration guide](migration.md) before installing the new binary.

1. Stop servers and writers. Record the Onto version and last processed cursor.
2. Back up the entire project including hidden `.onto/versions`, configuration,
   sources and audit files. Include the stopped SQLite database and any sidecar
   files, or take a matching PostgreSQL backup with `pg_dump -Fc` while writers stay stopped.
3. Restore into an isolated directory. For PostgreSQL, use `pg_restore` into an empty
   database and point `DATABASE_URL` there. Use the matching Onto binary.
4. Verify `onto snapshot list`, replay a known version, check `onto history` and
   compare the last event with the saved cursor before restarting writers.

Copies retain sensitive values even after upstream deletion. Protect them like the
originals. Identical bytes are stored once. Replay needs temporary space for a full
input set per endpoint. There is no automatic pruning. Failed captures can leave
unreferenced copies. Never delete individual files from the store.

## Read REST collections

Start in an empty directory. Choose a read-only account and put its bearer token
in `SHOP_ACCESS_TOKEN` through your secret manager. For rotating credentials, see [headless providers](#run-without-a-desktop-keyring). Bind the endpoint separately.
For an API returning `{"data":[{"id":"001","amount":120}],"next_cursor":null}`, run

```sh
export SHOP_HTTP_URL=https://api.example.com/orders
onto init "$SHOP_HTTP_URL" --alias shop --items data --cursor after next_cursor
onto test
onto author
```

Use your own public HTTPS hostname and fixed path on port 443. IP literals,
private addresses, redirects, query strings, fragments, escaped paths and
proxy settings are unsupported. The discovery URL must match the environment.
Only the alias and collection settings go into the project. Keep each alias
bound to one account and collection so existing corrections still refer to
the right records. Use a new project when the identity space changes.

For `--auth api_key`, set `SHOP_API_KEY` for the X-API-Key header. Use
`--auth none` for a public collection. Omit `--items` for a top-level array.
Choose one pagination mode and verify that the service sorts records consistently.

| Option | How Onto finds the end |
|---|---|
| No pagination | One response must contain every row. |
| `--cursor after next_cursor` | Send the next string as `after` until `next_cursor` is explicitly null. |
| `--next next after` | Read `next` until null. Links must keep the same origin and path with only the `after` parameter. |
| `--offset offset limit 100` | Start at zero and stop on a short page. The provider must honor the page size (1–1,000). |

Review the generated types and key. Use `--object orders` to override the
last path segment and append `orders=id` to select a verified key. Onto
skips nested, mixed, unsafe and all-null fields during discovery. A missing
member becomes null. Duplicate or blank keys, incompatible values and a
declared field missing from every row of a nonempty collection fail the read.

Author works offline. Grant only the fields you need, download the YAML,
replace the project file and update your policy tests. For example, grant
`local` reads on `orders.id` and `orders.amount`. Then run

```sh
onto test
onto doctor --connect
onto query local 'SELECT SUM(amount) FROM orders'
onto serve --local
```

Connected doctor reports requests, bytes and rows per alias. A read can fetch
every configured collection even with SQL LIMIT. Each operation allows 10 GETs,
10,000 records and 16 MiB of bodies across aliases within 15 seconds. Shorter
server deadlines and memory limits still apply. A failed page fails the read.
Onto never retries automatically. HTTP 429 pauses the alias in this process for
Retry-After or 60 seconds by default.

To reuse validated pages in the local server or stdio MCP, set
`cache_seconds: 30` under the object's `http` block (default 0, maximum 300).
Use identical options for all objects sharing an alias. Permissions and local
edits apply on every read. Previews, confirmations and direct writes recheck
the provider. Corrections stay in SQLite or PostgreSQL. Separate CLI commands
always start cold. Shared serving, snapshots and source reconciliation are
unavailable for projects with REST sources. See the [customer join walkthrough](specs/http-sources.md#1-walkthrough).

## Read Excel and Google Sheets

Start in an empty local project. Use one table per visible worksheet with
unique text headers starting at A1. Use letters, digits, underscores and
hyphens for tab names. Excel and Google Sheets headers can also contain spaces.
Onto trims surrounding whitespace and replaces each internal run of whitespace
with one underscore. For example, `User Story` becomes `User_Story`. Use this
name in YAML, key overrides and queries. Headers must remain unique ignoring
case after normalization. Hidden rows and columns and rows hidden
by filters still count. Only grants control what an agent can read.

For Excel, close the workbook and place it inside the project. To try the
[example workbook](../tests/operations.xlsx), download it into the project and run

```sh
onto init ./operations.xlsx
onto test
onto author
```

For Google Sheets, give a dedicated viewer access to the spreadsheet.
Choose browser login or supply a short-lived token externally. Both use the
[Sheets read-only scope](https://developers.google.com/workspace/sheets/api/scopes),
which covers **every spreadsheet the account can read**. Onto opens the
document you bind to each alias.

### Sign in to Google Sheets

1. Enable the Sheets API in your Google Cloud project. Follow Google's
   [desktop client setup](https://developers.google.com/workspace/sheets/api/quickstart/python)
   through creating a **Desktop app** OAuth client. Configure the read-only
   scope. For an External app in Testing, add the viewer as a test user.
2. Save the downloaded client JSON as `~/.config/onto/google-client.json`
   outside your project. Use a regular file owned by your OS user. Keep
   credentials out of chat, source control and agent configuration.
3. Run these commands from any directory and choose the viewer in your browser.

```sh
chmod 600 ~/.config/onto/google-client.json
onto auth login google
onto auth status google
```

Login needs a system browser on this machine, an available loopback port and
an unlocked macOS Keychain or Linux Secret Service. On Linux install
`xdg-open` and use a desktop session with a running keyring. Onto saves one
login per OS user. It stores the refresh token in the native credential store
and keeps access tokens in memory. Status checks local readiness only.

In an empty project, use the ID between `/d/` and `/edit` in the spreadsheet
URL. For the alias `sales`, leave `SALES_ACCESS_TOKEN` unset to use your login.

```sh
export SALES_SPREADSHEET_ID='<document-id>'
onto init sheets://sales
onto test
onto doctor --connect
```

- **Headless use.** Set `SALES_ACCESS_TOKEN` through a secret manager. A
  present variable always overrides the saved login, even if empty or expired.
  Renew direct tokens yourself and restart Onto, or use [a rotating provider or service account](#run-without-a-desktop-keyring).
- **Access fails.** Check the alias, document ID, viewer permissions and
  Sheets API enablement. Use `onto doctor --connect` in a trusted project.
  Onto refreshes saved access on demand. If Google rejects the grant, sign
  in again. External apps in Testing have a [seven-day refresh token lifetime](https://developers.google.com/identity/protocols/oauth2#expiration)
  with this scope.
- **Switch accounts.** Run login again, select the new viewer and restart
  running servers. Replacing the desktop client also requires a new login.
- **Sign out.** Run `onto auth logout google` to remove the local grant.
  External tokens and the client file remain. To withdraw consent, use
  [Google account connections](https://myaccount.google.com/connections).

### Review worksheets

The alias identifies one document. Never repoint it at another workbook with
existing edits. The numeric tab ID in YAML survives a tab rename.

By default discovery inspects every visible grid. Repeat `--sheet` to limit it.
For example, `onto init ./operations.xlsx --sheet orders orders=id` selects one
tab and verifies the key across all records. A unique `id` takes precedence
over a single eligible `*_id`. Otherwise specify the key explicitly. Check that
it will never change or be reused. If Onto asks for a key, append one of
the listed choices to the discovery command, for example
`onto init sheets://sales Sheet1=Story_Code`. A priority or title may be unique
today and change later. Add a permanent ID if no listed field is stable.
Sorting rows and moving named columns is safe.
A duplicate, blank or incompatible key blocks the read.

In Author, review the proposed types and identifier tags. Link `orders.buyer_id`
to `customers.id` as `buyer`. Grant `local` only `orders.id`, `orders.buyer_id`,
`orders.amount`, `customers.id` and `customers.name`. Download and review the
YAML, replace the configuration and update the generated denial cases for
the grants. Add an explicit denial for `customers.email`. Run `onto test`,
`onto doctor --connect` and `onto get local orders 001`. Expect Ana as the
buyer and no email. Author and offline checks use the declared schema alone.

Spreadsheet properties require `type: text`, `integer`, `real` or `boolean`.
Keys must be text or integer. Format IDs as text **before** entering values
like `001`. Number formatting alone cannot preserve leading zeroes. Missing
cells become null. Store dates, exact decimals and long IDs as literal text.
Discovery omits formula, error, date, mixed-type, unsafe-number and empty
columns. Declare an empty column manually if needed. An incompatible cell in
a declared column fails the read. Flatten merged cells and paste formula
results as values in a separate copy.

Use small, unencrypted, macro-free `.xlsx` files without links in the file
path. Limits include 16 MiB per workbook or Google response, 2,048 archive
entries, 32 MiB of expanded workbook parts and 500,000 cell slots. Service
budgets can lower these limits. Corrections only change Onto. Google Sheets
uses live reads and supports edit history. Projects containing remote sheets
cannot capture snapshots or review upstream changes. For Excel,
[recorded versions](#recorded-versions) include the **whole workbook**,
even hidden and unselected tabs. Keep snapshot backups private.

## Run without a desktop keyring

For a scheduled import, set credentials in the operator's environment. No desktop,
D-Bus or systemd service is required. A project can request a configured alias,
so run only trusted projects with access to those aliases. Keep provider settings
and secrets outside the project. Use different aliases for different accounts.

| Credential | Direct value | Mounted file | Credential command |
|---|---|---|---|
| Sheets bearer | `SALES_ACCESS_TOKEN` | `SALES_SHEETS_ACCESS_TOKEN_FILE` | `SALES_SHEETS_ACCESS_TOKEN_COMMAND` |
| REST bearer | `SHOP_ACCESS_TOKEN` | `SHOP_HTTP_ACCESS_TOKEN_FILE` | `SHOP_HTTP_ACCESS_TOKEN_COMMAND` |
| REST API key | `SHOP_API_KEY` | `SHOP_HTTP_API_KEY_FILE` | `SHOP_HTTP_API_KEY_COMMAND` |

The direct value wins even when empty or invalid. Otherwise configure **one**
provider per credential. A failed provider stops the read. Sheets uses the saved
desktop login only when no external provider is configured.

### Mount a rotating secret

Point the file variable to an absolute path in a trusted directory. Use a
regular UTF-8 file of at most 64 KiB owned by the process user or root, readable
by the process with no group or other permissions (typically 0400 or 0600).
Mounts using symlinks are supported. Onto checks the opened file and rereads
it on each credential lookup, removing trailing line endings. Rotate by replacing
the file atomically. The operator is responsible for issuing fresh tokens.

```sh
export SHOP_HTTP_URL=https://api.example.com/orders
export SHOP_HTTP_ACCESS_TOKEN_FILE=/run/secrets/orders-token
onto doctor --connect
```

### Ask a helper for short-lived credentials

For workload identity or a secret manager, supply a JSON argument array.
Use an absolute executable path and fixed arguments. Onto runs the helper
directly from `/` with the operator environment, closed stdin and discarded
stderr. Never put secrets in arguments. Keep the executable and its configuration
outside writable project directories.

```sh
export SALES_SHEETS_ACCESS_TOKEN_COMMAND='["/usr/local/bin/issue-token","sales"]'
```

Exit successfully within 15 seconds and print only a JSON object like
`{"access_token":"example","expires_in":3600}` to stdout (64 KiB maximum).
Use the same fields for an API key. Return a nonempty printable ASCII value
without spaces and a positive integer lifetime in seconds. Onto shares a
cached credential across concurrent reads in the process and requests another
on the next lookup with 60 seconds or less remaining.

### Read Sheets as a Google service account

Enable the Sheets API and share the spreadsheet with the service account's
email address as a viewer. Prefer a short-lived token helper where available.
For a [Google service account key](https://developers.google.com/identity/protocols/oauth2/service-account),
mount the JSON file under the same private file rules.

```sh
export SALES_SPREADSHEET_ID='<document-id>'
export SALES_SERVICE_ACCOUNT_FILE=/run/secrets/sheets-reader.json
onto init sheets://sales
```

Onto requests only the Sheets read-only scope from Google's fixed token
endpoint. It rereads the key file and refreshes cached access on key changes
or within 60 seconds of expiry. It never impersonates a user. Desktop login,
status and logout manage only the saved desktop account. Revoke service
account keys through Google.

## Read SQLite, MySQL and MariaDB

Start in a local project without an existing ontology. Choose **one** discovery command.
Repeat `--table` to select tables or omit it to inspect all eligible base tables.
Discovery reads catalog metadata. It creates a `local` purpose with no grants and
suggests identifier tags. Review those suggestions before allowing any reads.

For SQLite, put an existing standalone database inside your project and keep it out
of Git. Leave `DATABASE_URL` unset for a separate SQLite edit store.

```sh
onto init sqlite://./business.db --table customers --table orders
```

Use a regular file in rollback journal mode. Onto rejects WAL mode, journal side
files, symbolic and hard links, parent traversal and paths under `.onto`. If your
application uses WAL, take a consistent standalone backup using your database
tools. Copying the main file alone can omit committed data. Never delete journal
files to make a source open. The local edit store also rejects linked paths.

For MySQL 8.4 or MariaDB 11.4, ask for a dedicated account with direct SELECT
grants on the required tables. Set `SHOP_DATABASE_URL` privately in your environment.
Both engines use a URL shaped like `mysql://reader@db.example/sales?ssl-ca=/path/to/ca.pem`.
TCP connections require a trusted certificate matching the host. Local Unix sockets
can use the `socket` URL parameter. Roles, grant options, broader privileges and
unrecognized grant forms fail the reader check.

```sh
onto init mysql://shop --schema sales --table customers --table orders
# For MariaDB, use this instead in a fresh project
onto init mariadb://shop --schema sales --table customers --table orders
```

The alias maps to the uppercase environment variable with suffix `_DATABASE_URL`.
The schema must match the database in that URL. Keep credentials out of YAML,
command arguments and Git. The separate `DATABASE_URL` selects a PostgreSQL edit
store. Actions leave the upstream database unchanged.

After discovery, run `onto test` and `onto author`. Review the graph and grant the
fields needed for your task. Download the YAML, review the diff, replace the project
file and update the affected denial tests. Then run the following in a trusted copy.

```sh
onto test
onto doctor --connect
onto serve --local
```

The [orders walkthrough](specs/relational-sources.md#1-walkthrough) includes a
runnable SQLite fixture. For an existing ontology, discover in a scratch project
and add selected definitions in Author. Keep SQLite paths relative to the final
project. You can link and join database objects with files and PostgreSQL tables.

Discovery requires plain names and a readable single-column primary key.
Declared foreign keys between selected keys and columns become links. Views,
generated columns, binary data and unsupported types are omitted. Declare only
supported fields. A missing declared field fails the read. SQLite supports integer,
real and text columns with matching stored values. MySQL and MariaDB support
integer, floating-point and text columns plus exact decimals up to 38 digits.
Single-record reads return these decimals as strings to preserve precision.

Onto streams the columns each scan needs in batches. Simple integer and text
comparisons and null checks can run in the database. SQLite also rechecks
filters in DataFusion to preserve storage-class validation. Other filters run
locally. A limit reaches the database only when DataFusion can safely apply it
before local processing. MCP still buffers the result. The [CLI](reference.md#query-output) supports streaming exports.
Reads of separate tables may observe different moments. Projects with these
sources cannot use shared serving or source snapshots. Edit history remains available.

## Read PostgreSQL and join files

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
locally. Each scan requests only the columns it needs. PostgreSQL applies
simple comparisons against integer, boolean, date and text literals, plus
null checks. Values are bound as parameters. DataFusion evaluates unsupported
filters locally, including floating-point and decimal comparisons. Each scan
streams matching rows in batches within one read-only transaction. Two scans
of the same table can see different snapshots. Plain `EXPLAIN` plans the scan
without fetching rows. MCP still buffers the result. The [CLI](reference.md#query-output) supports streaming exports. Integers, booleans, floating-point values, dates
and fixed decimals up to 38 digits with scale between zero and precision
retain their types. Other values, including UUIDs and timestamps, use
PostgreSQL's text representation.

## Plan and test SQL transforms

In a local project, keep each transform in a regular project-relative
`.sql` file or use inline `sql`. Choose one definition per object. For
example, add this object under `objects` in the listings project.

```yaml
  StreetLeader:
    sql_file: transforms/street_leader.sql
    key: listing_id
    properties: {listing_id: {}, street_id: {}, rate: {}}
    materialize: {target: output/leaders.parquet}
```

Save the following query in `transforms/street_leader.sql`. It picks one
listing per street and breaks ties using the listing ID.

```sql
WITH priced AS (
  SELECT listing_id, street_id, CAST(price AS DOUBLE) / area_m2 AS rate
  FROM Listing WHERE area_m2 > 0 AND price IS NOT NULL
), ranked AS (
  SELECT *, row_number() OVER (
    PARTITION BY street_id ORDER BY rate DESC, listing_id
  ) AS position_in_street
  FROM priced
)
SELECT listing_id, street_id, rate FROM ranked WHERE position_in_street = 1
```

Use letters, digits, underscores and hyphens for directory and file names.
Avoid symlinks. Include SQL files in version control. Onto checks changes
to SQL content for build freshness, policy diffs and snapshot compatibility.
Restart long-running processes after changing a definition. The same
read-only DataFusion rules apply to inline and external SQL. Registered
table functions such as `range(1, 4)` can supply rows in a build.

```sh
onto build --plan
onto test transforms
onto build --all
onto build --all --check
```

The plan lists sources, virtual steps and fresh or stale targets in
dependency order. It can open sources, the edit store and publication
connections but publishes nothing. Use `onto build StreetLeader --plan`
to inspect one chain. A plan can succeed with stale targets. A freshness
check exits nonzero for stale targets. Building all targets visits shared
dependencies once.

`onto test transforms` checks live derived outputs for duplicate or null
keys and null partition values. It runs as a trusted local operator and
publishes nothing. To check business rules too, add `onto.transforms.yaml`
using the same purpose-scoped checks as `onto.metrics.yaml`. For example,
the listings project's owner can check that every street occurs once.

```yaml
one_leader_per_street:
  purpose: owner
  assert: SELECT count(*) > 0 AND count(*) = count(DISTINCT street_id) FROM StreetLeader
```

### Verify before publishing

Run `onto build --all --verify` or `onto build StreetLeader --verify` to
stage fresh candidates even when the input signatures match. Downstream
transforms read the staged results. Onto checks all derived keys and runs
both project suites (`onto.transforms.yaml` and `onto.metrics.yaml`) when
present. Keep those files under version control. Without them only the
built-in key and partition checks apply. Unselected objects use live data.

A failed check leaves every previous output in place. Verification checks the
combined result for key merges and partition replacement. Use stable inputs
and allow time and disk space to export the combined tables. Database locks
can remain held throughout validation.

Verified builds publish related tables together.

- SQLite tables in one file share a transaction.
- PostgreSQL tables using one writer alias share a transaction across schemas.
  For example, `postgres://warehouse/sales/orders` and
  `postgres://warehouse/reports/totals` commit together.
- MySQL and MariaDB stage InnoDB tables and swap all targets for the same
  writer alias and database with a single multi-table `RENAME TABLE`.

Use one alias for tables that must change together. Different aliases commit
independently even when they connect to the same server. Separate SQLite
files, Parquet files and S3 objects also publish independently. A failure
during publication can leave earlier groups published.

## Merge keys or replace partitions

By default, a stale target gets the full query result. To keep previously
published rows across batches, choose **one** of the following strategies
in the object's `materialize` block.

```yaml
materialize:
  target: output/orders.parquet
  merge: true
```

A merge replaces matching object keys, inserts new keys and preserves keys
absent from the batch. To remove obsolete rows within a group, deliver the
complete group and use its column as the partition instead.

```yaml
materialize:
  target: postgres://warehouse/reporting/orders
  replace_partitions: order_day
```

Each incoming day replaces all previously published rows for that day.
Missing days survive. An empty batch clears nothing. Use a declared,
non-null partition column and a unique non-null object key. A key that
moves between days must have its old day replaced too. With either strategy,
the first build publishes just the incoming batch.

**Use `--full` only with complete input.** It discards previously retained
rows throughout the requested chain. Use it after a definition change that
should also affect history. Onto runs the SQL you supply on each stale build.
Supply the batch through the source or a SQL filter. Onto does not track a
source watermark or infer deletions.

All six destinations support both strategies. PostgreSQL changes matching
rows in a transaction. SQLite, MySQL and MariaDB preserve other rows during
table replacement. Local and S3 Parquet combine previous and incoming rows
into a new file, so allow temporary disk space and grant the S3 writer
permission to read the previous object. Partitions here are logical groups
within a target. A downstream build consumes the accumulated result, while
ordinary queries and transform tests evaluate the current SQL.

## Build SQL transforms to Parquet

Choose a local file, [S3 object](#publish-to-s3) or [database table](#publish-to-a-database).
A derived object runs its SQL when you query it. To save the result for
another project or a downstream job, add `materialize.target`. For example,
add this object under `objects` in the [listings project](../examples/listings/ontology.yaml).

```yaml
  StreetCounts:
    sql: SELECT street_id, listings FROM StreetStats
    key: street_id
    properties: {street_id: {}, listings: {}}
    materialize: {target: output/street_counts.parquet}
```

From the project directory, run

```sh
onto build StreetCounts
onto build StreetCounts --check
onto build StreetCounts --full
```

Onto computes `StreetStats` from the listings and streets, applies current
source edits and writes just the two declared columns. To save the
intermediate result too, add `materialize: {target: output/stats.parquet}`
under `StreetStats`. The same command builds it first and reads that file
for the next step. Ordinary CLI and MCP queries still run the live SQL.
A separate project can declare `source: output/street_counts.parquet`
relative to its own directory to read the saved result.

**Run builds as a trusted local operator.** The file contains unmasked
values and has owner-only permissions. Anyone who can read a copy can see
those values without a purpose or justification. Protect the output
directory and exclude it from version control. Shared projects use
[PostgreSQL publication](../examples/aggregates/README.md) instead.

Use a unique project-relative path outside source folders. Use letters,
digits, underscores and hyphens in each path component, followed by
`.parquet` on the filename. Onto creates missing directories and refuses
symlinks and unrelated files. It replaces each file atomically after a
successful write. If a later step fails, earlier files may already be new.

- The default build skips fresh files and rewrites each stale file in full.
  It tracks local file metadata, current edits, SQL, declared columns and
  Onto version in a fingerprint stored in the Parquet footer.
- `--check` reports fresh or stale for each target and exits nonzero if a
  build is needed or a check fails. It can open sources and the edit store
  but leaves output files alone.
- `--full` rebuilds every target in the dependency chain. Use it after
  restoring files with preserved metadata. Keep inputs stable during builds.
- Database, URL and spreadsheet inputs and volatile expressions such as
  `random()` require a rebuild on every run. Schedule the build itself for
  these sources.

## Publish to S3

In the [StreetCounts example](#build-sql-transforms-to-parquet), change the target line to

```yaml
    materialize: {target: s3://analytics/derived/street_counts.parquet}
```

Give the operator a dedicated writer for the destination prefix. Set
`ONTO_BUILD_AWS_ACCESS_KEY_ID`, `ONTO_BUILD_AWS_SECRET_ACCESS_KEY` and
`ONTO_BUILD_AWS_REGION`. For temporary credentials also set
`ONTO_BUILD_AWS_SESSION_TOKEN`. Use `ONTO_BUILD_AWS_ENDPOINT` for compatible
services. Reserve `ONTO_BUILD_AWS_ALLOW_HTTP=true` for isolated test endpoints.
Ordinary S3 reads continue to use `AWS_*`.

Run `onto build StreetCounts`. The writer needs permission to inspect the
object, distinguish a missing key from denied access and put the object.
Use a private bucket. Output contains **unmasked data**. The endpoint must
support conditional PUT, conditional multipart completion and user metadata.
Onto checks ownership and applies the write condition when publishing the
object. A conflict fails even with `--full`. Inspect the destination before
retrying.

Allow local disk space for the staged Parquet file. Files up to 8 MiB use
one PUT. Larger files upload one part at a time. Parts start at 8 MiB and
grow only when needed to stay within 10,000 parts. Grant the writer
`s3:AbortMultipartUpload` so Onto can discard incomplete uploads after a
failure. Configure a bucket lifecycle rule to clean up abandoned parts if
the process is interrupted or the endpoint becomes unreachable.

Use a unique key outside source prefixes with the same path component
rules as local Parquet.

## Publish to a database

Replace the `materialize` line in the [StreetCounts example](#build-sql-transforms-to-parquet)
with one of these targets. Quote SQLite URLs to keep the table name in the value.

| Engine | Target | Writer configuration |
|---|---|---|
| SQLite | `'sqlite://./warehouse.db#street_counts'` | Private project file |
| PostgreSQL | `postgres://warehouse/reporting/street_counts` | `WAREHOUSE_BUILD_DATABASE_URL` |
| MySQL | `mysql://warehouse/reporting/street_counts` | `WAREHOUSE_BUILD_DATABASE_URL` |
| MariaDB | `mariadb://warehouse/reporting/street_counts` | `WAREHOUSE_BUILD_DATABASE_URL` |

Try SQLite locally with this line under `StreetCounts`.

```yaml
    materialize: {target: 'sqlite://./warehouse.db#street_counts'}
```

```sh
onto build StreetCounts
onto build StreetCounts --check
sqlite3 warehouse.db 'SELECT * FROM street_counts'
```

Onto creates the table on the first build. Use a dedicated output database
or schema. Keep the tables independent, with no foreign keys, custom indexes
or triggers. Protect access to **all published values**. Onto checks the
ownership marker and physical columns before rebuilding. A different key
or incompatible schema requires a new target. Leave table comments and
SQLite table definitions intact. Freshness tracks inputs, so use `--full`
to repair changed rows.

- **SQLite** creates an owner-only file in an existing directory. Use a
  separate `.db`, `.sqlite` or `.sqlite3` file with mode 0600 and no links.
  Table replacement runs in one transaction.
- **PostgreSQL** uses a temporary staging table and replaces rows in one
  transaction. Give the writer TEMP on the database and USAGE and CREATE
  on the schema. Use `sslmode=verify-full` for TCP.
- **MySQL and MariaDB** use a `mysql://` writer URL selecting the named
  database. Use verified TLS with `ssl-ca` or a local socket. Grant SELECT,
  INSERT, CREATE, DROP and ALTER within the output database. Onto loads
  an InnoDB staging table, then renames both tables atomically. An interrupted
  job can leave `__onto_new_` or `__onto_old_` tables. Check for active
  builds before removing leftovers.

Only the operator needs `<ALIAS>_BUILD_DATABASE_URL`. Keep it separate from
the reader and edit-store credentials. The declared key becomes a non-null
primary key. Integers must fit signed 64 bits. Booleans become 0 or 1,
finite floating-point values use double precision and strings use text
(MySQL and MariaDB text keys allow 512 characters). Cast other types
explicitly in SQL, for example `CAST(amount AS VARCHAR)` for exact decimal text.

For all destinations, `--check` inspects freshness without publishing and
`--full` rebuilds the chain. See [incremental builds](#merge-keys-or-replace-partitions) before using it on batch inputs.
A changed remote or database intermediate feeds downstream steps from its
local staging file. A fresh one can be evaluated from its SQL if a downstream
step needs rebuilding. Keep inputs stable and allow local temporary space.
Ordinary builds publish one target at a time. For grouped publication,
[verify before publishing](#verify-before-publishing).

## Review policy changes

From a project directory compare the working ontology, including uncommitted edits, against the same path at a local Git revision. Explicit base files work outside Git. `ONTO_DIR` selects the project while the explicit file is relative to the invocation directory.

```sh
onto diff main
onto diff --from previous.yaml --json --check
onto test
```

The offline comparison evaluates effective reads and actions, including wildcard grants and identifier justifications. It also checks filters, assignments, approval thresholds, rules and source bindings. Publication changes to the input view name, date, dimensions, age limit, incremental tracking or metric reference require review. Review changes to the underlying PostgreSQL view SQL separately. Changed SQL or complex predicates need review. It never opens source data or checks current service state. A comment-only shared policy change can still invalidate pending reviews on activation.

Plain diff returns 0 for a completed comparison. With `--check`, expansions and uncertain changes return 1. Reductions remain visible and can break callers. Errors return 2 with diagnostics on stderr. See the [version 1 JSON example](specs/policy-safety.md#output-contract). Run policy tests separately to check expected behavior.

### Diagnose configuration

Run `onto doctor` for offline checks of configuration, file access, required environment settings and reviewer coverage. On a trusted host, `onto doctor --connect` also probes PostgreSQL catalogs and shared loopback health endpoints, allowing five seconds per probe. Shared projects also plan the candidate objects and rules unless a source uses S3.
Planning can read local files, including all CSV rows. For a shared candidate use
`onto doctor --preflight` to include S3 and skip the running service probes.
Neither command activates the candidate, runs migrations, authenticates with OAuth
or contacts Stripe. See the [shared service procedure](shared-service.md). Warnings and skips alone exit 0, failed checks exit 1 and bad usage exits 2.

### Check pull requests

The [GitHub Action](../action.yml) requires a verified v1.1.0 Linux x86-64 archive. Obtain the reviewed release commit and archive SHA-256 independently of the candidate branch. In a consumer repository, set `ONTO_ACTION_COMMIT` to that full 40-character commit and `ONTO_ARCHIVE_SHA256` to the 64 lowercase hex digits for `onto-linux-x86_64.tar.gz`. Set `ONTO_CHECKOUT` to your trusted Onto checkout at that commit and render the [workflow template](../examples/github/policy-review.yml).

```sh
mkdir -p .github/workflows
sed -e "s/ONTO_ACTION_COMMIT/${ONTO_ACTION_COMMIT:?}/" \
    -e "s/ONTO_ARCHIVE_SHA256/${ONTO_ARCHIVE_SHA256:?}/" \
    "$ONTO_CHECKOUT/examples/github/policy-review.yml" > .github/workflows/onto-policy.yml
```

Review the pins before committing. Change `project` for a nested ontology. The action defaults to the pull request base and head commits. Both must exist locally. To compare other revisions supply full `base` and `candidate` SHAs. The job summary distinguishes review required from comparison unavailable. Completed comparisons export `expand`, `reduce` and `uncertain` counts.

Start with a non-required check. Protect the workflow and decide how your team reviews intentional expansions before requiring it. Keep permissions read-only and never provide secrets or run candidate scripts in this job. The check has no approval override. Keep connected diagnostics out of pull request workflows.

## Check business metrics

Run `onto test metrics` in a trusted local project before publishing a dashboard.
Unlike offline policy tests, this reads live governed views with edits applied.
Give the review purpose access to the aggregate and an independently supplied
finance total for the same period, currency and population. Keep the dashboard
purpose separate. Save named checks in `onto.metrics.yaml`.

```yaml
positive:
  purpose: review
  assert: SELECT total > 0 FROM revenue
paid_total:
  purpose: review
  reconcile: SELECT r.total, f.total AS expected FROM revenue r CROSS JOIN finance f
```

Each scalar check must return exactly one row. An assertion requires one true boolean.
Reconciliation requires two equal, non-null integers or decimals of the same
type, including precision and scale. Use integer minor units or cast both sides
explicitly to a common exact type. For grouped results supply two separate queries.

```yaml
daily:
  purpose: review
  actual: SELECT day, currency, sum(cents) FROM sales GROUP BY day, currency
  reference: SELECT day, currency, total_cents FROM finance_daily
```

The last column is the exact measure. All earlier columns form the key in
order. Use matching types. Both queries must return at least one row, with
unique keys, no nulls and identical totals for the same set of keys. Row
order is irrelevant. Keep results small enough to fit in memory.

Run against stable inputs because
checks do not share a transaction. The command prints check names and outcomes
and exits nonzero on any failure or error. It supplies no identifier justification.
A passing local suite does not automatically publish or block reads.

Use `onto test metrics --details` in a private terminal to see missing, extra
and changed group counts plus up to five examples from the check’s purpose.
Samples show at most eight key fields and 100 characters per value. Keep
these results out of public logs. For definition changes, add `--details`
to `onto diff` to see the old and new metric definitions, including in JSON.

For shared PostgreSQL summaries, set `materialize.metric_reference` to a
separate `schema.view` with the tenant key, date, dimensions and all declared
metrics. Each refresh compares the entire tenant-month by key and exact
value in the publication transaction. A mismatch rolls back the update and
marks the attempt failed. Use `query_fresh` to require successful coverage.
See the [publication guide](../examples/aggregates/README.md).


## Gate dashboard reads on source quality

In a local project, add a nonempty list of source objects with quality checks
to a purpose in `ontology.yaml`. Include every upstream source you depend on.

```yaml
purposes:
  dashboard: {reads: [revenue.*], require_quality: [orders]}
```

Run `onto status --refresh --check` after changing the project or inputs and
schedule refreshes within each source's `check_every`. Every new query or get
for this purpose requires a current pass on all listed sources. Warnings,
missing baselines, missing or expired evidence and corrections to checked
fields block the entire purpose. Historical replay cannot use live evidence.
Keep a separate review purpose for diagnosis. A blocked read reveals that a
gate did not pass, even when the source itself is hidden.

For local files, gated reads and catalog quality indicators compare file
metadata for every checked source and linked dependency, including the
part list for folders. Refresh after upgrading or replacing inputs. Plain
status still reports the saved observation offline. Remote changes and
rewrites preserving metadata can go undetected between refreshes. Keep
inputs stable during queries because these checks do not lock files.
It does not run metric tests, revoke displayed results, gate edits or restrict
operator commands. Shared projects do not collect local quality observations.

## Define a metric

Add `metrics` to an object in `ontology.yaml`. Each key names an existing
output property. For example, a daily revenue view could declare the following.

```yaml
metrics:
  paid_cents:
    owner: Finance
    unit: USD cents
    inclusion: Orders paid during the day, excluding refunds
    rollup: sum
    grain: [day, region]
    time: {kind: window, field: day, period: day, timezone: UTC}
```

Grain lists the fields that together identify one result row. Use `grain: []`
for a single total and `time: {kind: all_time}` for an unbounded measure.
A window's field must belong to the grain. Materialized metrics must match
the publication date and all configured dimensions within a tenant.
Use `sum`, `min`, `max` or `none` for combining rows. For example, use
`none` for a ratio that needs recalculation from its numerator and denominator.

The source or derived SQL implements the calculation. Onto validates references
and checks window timezones against the IANA database (for example, UTC or
Africa/Johannesburg). It does not convert timestamps or interpret period or
inclusion text. Review changes with `onto diff` and test against independent
totals. Keep owner and inclusion text suitable for readers of the metric.
Edit definitions in YAML. See the [dashboard example](../examples/aggregates/ontology.yaml).

Run `onto metrics dashboard` for an offline JSON preview of a purpose's catalog.
MCP `describe` returns definitions under each object's `metrics` and Explorer
displays them alongside the fields. Readers must be able to read the measure
and every grain field without justification. Catalog visibility says nothing
about freshness, quality or whether a particular user has a session.

To test the example's grain in a local project, add a case to `onto.metrics.yaml`
and run `onto test metrics`. Here the object is named `revenue`.

```yaml
one_row_per_day_and_region:
  purpose: review
  grain: revenue.paid_cents
```

The check requires at least one visible row, no null grain values and no
duplicate combinations. An empty grain requires exactly one row. Check for
missing days or regions separately against a reference calendar or roster.
