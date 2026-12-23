# Onto product specification

**Draft for review · 23 December 2026**

Give an AI agent a useful job on existing business data. Let the operator define what the agent can see and change, verify those limits before connecting it, and inspect the result afterward.

The first release succeeds when a developer can **see a permitted correction and a blocked disclosure in under two minutes**, then repeat the exercise on their own files without writing an MCP server.

## Roadmap

The next release lets dashboards require fresh coverage in one call and operators refresh only affected groups.

| Version | Status | What users can do |
|---|---|---|
| [v0.12.0 · Action playground](action-playground.md) | Released | Try a richer starter dataset, compare before and after values, and explicitly confirm a local edit. |
| [v0.13.0 · Temporal ontology](temporal-ontology.md) | Released | Capture source snapshots, inspect record history, query recorded versions, undo eligible edits and follow the event feed. |
| [v0.14.0 · Source reconciliation](source-reconciliation.md) | Released | Review upstream changes masked by corrections. Keep the correction, accept the source or replace the correction. |
| [v0.15.0 · Ontology exploration](ontology-exploration.md) | Released | Follow incoming relationships and navigate the graph in both directions. Operators can compare what different purposes may see and do. |
| [v0.16.0 · Visual ontology authoring](visual-ontology-authoring.md) | Released | Create and edit objects and relationships visually, validate policies and export YAML for review in Git. |
| [v0.17.0 · Relational sources](relational-sources.md) | Released | Connect read-only SQLite, MySQL and MariaDB sources and discover tables, keys and relationships. |
| [v0.18.0 · Spreadsheet sources](spreadsheet-sources.md) | Released | Discover Excel and Google Sheets tabs, confirm stable keys and keep corrections attached when rows move. |
| [v0.19.0 · HTTP sources](http-sources.md) | Released | Join read-only REST collections to existing objects with bounded pagination, rate limits and optional caching. |
| [v0.20.0 · Native Google authentication](google-auth.md) | Released | Sign in from the terminal, refresh Sheets access automatically and sign out locally. |
| [v0.21.0 · Guided source onboarding](guided-onboarding.md) | Released | Choose worksheets or tables, review field grants and open Explorer. Preview spreadsheets without declaring a permanent key. |
| [v0.22.0 · Relationship discovery](relationship-discovery.md) | Released | Find likely links across sources, inspect unmatched references and approve relationships in Author. |
| [v0.23.0 · Schema drift and guided migration](schema-drift.md) | Released | Compare live sources with a reviewed schema, trace broken dependencies and approve simple column renames in Author. |
| [v0.24.0 · Data freshness and scheduled monitoring](source-freshness.md) | Released | Check source health and update times, schedule checks and see permission-aware warnings in Explorer and MCP. |
| [v0.25.0 · Natural language ontology authoring](natural-language-authoring.md) | Released | Create or revise an ontology conversationally, review the effects on access and export validated YAML. |
| [v0.26.0 · Data quality rules and anomaly detection](data-quality.md) | Released | Check values and relationships, detect unusual changes against an approved baseline and surface permission-aware warnings. |
| [v0.27.0 · Cross-source record reconciliation](cross-source-reconciliation.md) | Released | Confirm identities across sources, resolve field conflicts and query unified records with provenance. |
| [v0.28.0 · First-run usability](first-run-usability.md) | Released | Set up local files interactively, find command examples and recover from empty Explorer results. |
| [v0.29.0 · Release hardening](release-hardening.md) | Released | Run upgrade rehearsals, client checks and performance comparisons. |
| [v1.0.0 · Stable release](stable-release.md) | Released | Rely on documented compatibility guarantees for projects, commands, MCP tools and stored decisions. |
| [v1.1.0 · Materialized aggregates](materialized-aggregates.md) | Released | Refresh tenant-scoped PostgreSQL summaries and check how current the published results are. |
| [v1.2.0 · Dashboard coverage](../../examples/aggregates/README.md) | Released | Limit monthly ranking to the requested month, check registered months through MCP and print the CLI version. |
| [v1.3.0 · Reliable dashboard reads and incremental refreshes](dashboard-refresh.md) | In progress | Require fresh results across a month range and opt into tracked refreshes with full-month recovery. |

## Who chooses Onto and why

The first user is a developer responsible for an internal operations agent. Their data already lives in files or a database. They can give the agent a SQL tool today. The difficult part is letting it fix a record without also allowing arbitrary writes or exposing unrelated personal data.

They should choose Onto when they can review one change in Git that answers three questions.

1. What will the agent learn about my data?
2. Which business operations can it perform, and under what conditions?
3. How can I prove the boundaries hold and see what happened?

The operator owns the configuration, credentials and deployment. The agent receives a purpose-bound MCP connection. A reviewer can inspect policy tests and edit history without running an LLM.

## Starting point

The [current implementation](../../README.md) reads local and S3 JSON and Parquet, exposes linked and SQL-derived objects, evaluates Cedar policies, and makes validated actions available over CLI and stdio MCP. PostgreSQL stores edits. Onto overlays them on subsequent reads. Identifier access is logged locally. OpenLineage is optional.

**An Onto correction is visible to Onto consumers only.** Someone reading the source file directly still sees the original value. The CLI operator can choose any purpose, attribution comes from the local environment, and concurrent edits can overwrite one another. A local agent that can read the files or launch another CLI can bypass the intended boundary.

Everything below is proposed. The commands and outputs describe acceptance criteria for future releases.

## Release 1 — Try it locally and prove the rules

### The first two minutes

Ship prebuilt binaries for macOS arm64 and Linux x86-64 with checksums. The clock starts when the binary is available on PATH. No Rust toolchain, database server, cloud account, model or MCP client is required.

```sh
onto demo
```

Use the [listing fixture](../../examples/listings/ontology.yaml) and the real authorization, query and action paths. Show the purpose and result of each step. A successful run should tell this story.

```text
listing-maintenance   Read listing 1 and its agent       Price 120000
listing-maintenance   Ask for the agent's phone          Hidden by policy
listing-maintenance   Try a price of -1                  Rejected by price > 0
listing-maintenance   Correct the price to 125000        Recorded with reason
owner                 Read the street total              330000 → 335000
operator              Inspect listing history            1 edit, 120000 → 125000
```

Run each demo in a fresh temporary workspace with bundled data and a local SQLite log. Ignore ambient project configuration, database and lineage settings. Make no network calls. Clean up on exit. Return nonzero if an expected denial, value or history check fails. End with the command to try a local dataset.

Record a short walkthrough from this same executable scenario so the public demo and release checks stay aligned.

### Bring one dataset

From an empty project directory containing a data folder, run the following.

```sh
onto init ./data
```

Inspect supported local files and write a reviewable `ontology.yaml` in the working directory. Print the objects discovered, evidence for candidate keys and relationships, possible identifiers, skipped inputs and next steps. Never overwrite an existing ontology. Never print sample values.

- Support existing local formats and headered UTF-8 CSV. Read CSV fields as text initially to preserve values such as account numbers with leading zeroes. Report duplicate headers and malformed rows with file and row context.
- Accept a candidate key only after verifying uniqueness and non-nullness across the dataset. If ambiguous, show candidates and require an explicit selection. Omit unresolved objects and explain how to retry. If none qualify, write nothing and exit nonzero.
- Suggest links from matching names and compatible types. Leave links commented out until reviewed. Flag likely identifiers such as email and phone with the existing `identifier` tag. Explain that detection is incomplete.
- Generate empty grants and no actions. Adding a source column later must never expand the published schema automatically. Keep credentials and raw records out of generated files.

For a file named `Listing.parquet` with a verified `listing_id` key, the operator might review the generated properties and add this permission and action.

```yaml
purposes:
  listing-maintenance:
    reads: [Listing.listing_id, Listing.price]

actions:
  CorrectPrice:
    on: Listing
    set: [price]
    rules: ["price > 0", "price < 100000000"]
    purposes: [listing-maintenance]
```

The operator can now check the grant, test it, connect a client, and inspect a correction after the session.

```sh
onto explain listing-maintenance Listing.price
onto test
onto mcp listing-maintenance
# In a separate terminal after the agent makes a correction
onto history Listing 1
```

### Verify before connecting

`onto explain <purpose> <Object.property>` reports **allowed**, **requires justification** or **denied**, with the matching grant or missing permission and any relevant tag. Evaluate the same policy as runtime. Never read a source row. Unknown names are errors.

`onto test` reads operator-authored cases from `onto.tests.yaml`. Ship cases with the demo and generate a starter file during init without overwriting existing tests. For example, these cases target the bundled ontology.

```yaml
fixtures:
  Listing:
    - { listing_id: 1, price: 120000 }
cases:
  - purpose: listing-maintenance
    read: Agent.phone
    expect: denied
  - purpose: agent-outreach
    read: Agent.phone
    expect: requires_justification
  - purpose: listing-maintenance
    action: CorrectPrice
    key: "1"
    set: { price: -1 }
    reason: Check the lower bound
    expect: rule_rejected
```

Read cases check effective grants. Action cases use isolated fixture rows and the real validation path. Never submit edits or invoke external services. Report expected and actual outcomes per case. Missing fixtures, errors, empty suites and mismatches fail CI. A missing row cannot satisfy an expected rule rejection.

`onto history <Object> <key>` shows timestamp, actor, purpose, action, reason and changed fields with before and after values in edit order. History and explanations are local operator commands. Do not expose them as agent tools since they can reveal restricted values or schema.

### Storage and compatibility

Use a project-local SQLite log under `.onto/` when no database is configured. Print the selected backend and location to stderr on first use. Keep MCP stdout reserved for protocol messages. Keep local state and audit files out of version control.

Existing PostgreSQL deployments keep using `DATABASE_URL`. If configured storage fails, stop with an error. Never silently switch databases. Changing backends does not migrate history. Both backends must preserve validated values, edit order, append-only behavior through the application and derived-object results. A local file owner can modify SQLite directly.

Keep current YAML, CLI commands and MCP tool names working. Preserve the distinction between a masked SQL field (NULL), an omitted field in `get`, and an object with no readable fields (zero rows). A justification never grants a missing permission.

### Release gates

- In a clean environment on each supported platform, run the demo twice offline. Each run finishes within two minutes, records exactly one edit and leaves the working directory untouched.
- In a usability trial, at least four of five developers unfamiliar with Onto connect a supplied file and run a permitted query within ten minutes using only the quick start. Record where they get stuck.
- Run the same correction suite against SQLite and PostgreSQL. Restart the process, verify the new street total and compare source checksums. Rejected actions leave no edit.
- Exercise a real stdio MCP session under both demo purposes. Maintenance cannot retrieve a phone even with a reason. Outreach cannot discover or invoke the correction. A justified outreach read creates exactly one identifier audit entry.
- Deliberately broaden a grant and verify that an existing denial test fails. Verify that discovery alone exposes no records and that rerunning init preserves hand edits.

## Release 2 — Deploy a shared service

The [v0.3.0 security specification](security.md) defines the first identity and isolation milestone. The [v0.4.0 shared edit specification](edits.md) proposes the remaining concurrency, retry and central audit guarantees.

The first shared deployment targets a team connecting an operations agent to PostgreSQL. Keep source credentials separate from the edit database. Use a read-only source role, explicit schema and table selection, and declared primary and foreign keys for discovery. Keep the edit overlay semantics. Add S3 discovery after local discovery is reliable.

Before claiming isolation between users or tenants, require all of the following.

- **Identity and purpose.** Authenticate remote MCP clients. Bind a verified actor and allowed purpose on the server. Reject unauthorized choices, support revocation and keep source credentials outside the agent environment.
- **Row boundaries.** Enforce tenant scope before joins, aggregates, derived SQL, linked reads and action lookup. The current full-data derivation model needs explicit review here. Test two tenants with overlapping record keys.
- **Reliable edits.** Scope history by tenant and dataset. Require a record version for changes and atomically reject stale edits. Bind retry keys to the caller, operation and payload. Replays return the original result. Reusing a key for different input fails.
- **Accountability.** Correlate decisions, identifier reads and edits by request ID, actor, purpose and policy revision. Restrict history access and redact protected fields. Fail closed if required auditing is unavailable.

The release gate is an end-to-end test in which two tenants use the same service, a permission is revoked during a session, and two agents race to edit one record. No cross-tenant disclosure, post-revocation access, duplicate edit or silent overwrite is acceptable.

## Release 3 — Execute approved business operations

The [v0.5.0 human approval specification](approvals.md) introduces preview, review and atomic approval of shared Onto edits. The [v0.6.0 sandbox refund specification](execution.md) extends that workflow to external execution and reconciliation.

Prove the design with a sandbox payment provider. A support agent investigates duplicate charges and requests refunds. Use integer minor units and an explicit currency. For USD, require finance approval above 50,000 cents. Reject requests exceeding the remaining refundable balance.

1. Preview the proposed effect, rules and required approvals without side effects.
2. Bind the request to the actor, target, amount, currency, reason, record version and policy revision. A distinct authorized reviewer can approve or reject it. Expired or changed requests need fresh review.
3. Recheck authorization, rules and source state immediately before execution. Send only approved parameters to an operator-configured destination. Keep credentials server-side.
4. Persist the provider reference and outcome. On timeout, reconcile using the same idempotency key before retrying. Show an unknown outcome as pending reconciliation. Only confirmed provider success counts as a refund.
5. Support compensating actions where the underlying operation permits them. Preserve the original history. Never promise that an irreversible payment can be undone.

The demo has seven eligible refunds. Five execute immediately and two await review. Reject one and approve one. A retry after a simulated lost response must leave exactly six provider refunds, one rejection and a traceable decision for each request.

## Release 4 — Try, inspect and deploy

The [v0.7.0 adoption specification](adoption.md) proposes a five-minute offline refund walkthrough, a read-only HTML inspector, a Docker Compose deployment and a real Stripe sandbox validation checklist. A developer should be able to explain the approval decision and trace the outcome before configuring a shared service.

## Release 5 — Review policy changes before deployment

The [v0.8.0 policy change safety specification](policy-safety.md) proposes an offline comparison of effective permissions, project diagnostics, a GitHub Action and MCP client compatibility checks. A reviewer should see an access expansion even when the proposed policy tests pass.

## Release 6 — Operate a shared service under load

The [v0.9.0 production readiness specification](production.md) proposes request tracing, private metrics, bounded execution and graceful shutdown. Verify safe recovery, exercise real HTTP clients and publish reproducible performance evidence before claiming production readiness.

## Release 7 — Serve a local ontology

The [v0.10.0 local serving specification](local-serving.md) proposes a synthetic starter, purpose-bound HTTP on loopback and a read-only browser explorer. A developer should fetch the first linked record within two minutes, then connect an MCP client without configuring a shared service.

## Release 8 — Explore records and relationships

The [v0.11.0 explorer specification](explorer.md) makes records the default view. Find a record without SQL, follow a relationship, return to the same filtered page and see the objects and links available to the current purpose.

## Release 9 — Preview and confirm local actions

The [v0.12.0 action playground specification](action-playground.md) adds an opt-in editable starter. Preview a correction, see which checks pass, compare values and explicitly confirm one local edit from the explorer.

## Release 10 — Reconstruct recorded versions

The [v0.13.0 temporal ontology specification](temporal-ontology.md) combines opt-in source snapshots with the edit log. Compare historical records, trace derived changes, undo an eligible correction and resume a local event feed.

## Release 11 — Reconcile source changes

The [v0.14.0 specification](source-reconciliation.md) describes how operators review source changes hidden by corrections and choose which value future reads should use.

## Release 12 — Explore the ontology in both directions

The [v0.15.0 specification](ontology-exploration.md) adds incoming records and two-way graph navigation. Operators can compare field, link and action access for two purposes in one local project.

## Scope and decisions to revisit

Keep YAML in Git, SQL for queries and rules, and MCP as the agent interface. No embedded model, hosted account or graph database is required. Keep decisions in the authenticated reviewer CLI. The proposed inspector is read-only.

Three decisions should follow evidence from early users.

- If most pilots need live PostgreSQL before they can try Onto, move the read-only connector into the first release.
- If downstream applications must see corrections immediately, prioritize a narrowly scoped write-through action for one system before adding more read connectors.
- Evaluate the read-only inspector with reviewers before considering a full administration UI.
