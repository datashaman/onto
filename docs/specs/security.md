# Onto v0.3.0 security specification

**Draft for review · 20 December 2026 · Baseline v0.2.0**

Two organisations share one Onto service. Both have order `42`. A sales agent can read and correct its own order, see the revised total and follow the customer link. The other organisation's order must have no effect on those results. Revoking the agent's assignment must stop the next call, even over an open connection.

This is the identity and isolation milestone of [Release 2](original-plan.md#release-2--deploy-a-shared-service). The commands and configuration below are proposals. The full shared deployment gate still requires the concurrency, retry and central audit work planned for v0.4.0.

## Trust boundary

The operator controls the service, identity provider, ontology, assignments, source credentials and edit store. Treat clients, prompts, SQL, tool arguments and session identifiers as untrusted. Agents can reach the HTTPS MCP endpoint only. They must have no shell on the host, direct storage access, or access to the operator's environment.

Keep existing CLI and stdio behaviour for local projects. A project declaring shared security must refuse unscoped data commands and `onto mcp <purpose>`. Offline policy checks and discovery remain operator operations. Never start a shared listener implicitly or fall back to local mode after an error.

## Bind identity before dispatch

Start the proposed service with `onto serve`. Run one service instance behind an operator-managed HTTPS endpoint. Use [MCP HTTP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) with an external OAuth authorization server. Publish protected resource metadata. Onto does not issue tokens.

1. Authenticate every protected HTTP request, including initialization, tool listing and calls. Accept bearer access tokens only in the Authorization header. Use authenticated HTTPS introspection at the configured issuer. Require an active, unexpired token for this exact resource, the `onto:use` scope, a stable subject and a client ID. Never forward tokens to sources.
2. Match the verified issuer, subject and client ID to exactly one operator assignment. Resolve tenant and purpose from that assignment. A service account gets its own subject. Record both subject and client for delegated calls. Ignore `$USER` and reject attempted identity, tenant or purpose overrides. A justification can satisfy an identifier rule only.
3. Bind any session to that identity and assignment. Recheck the token and current assignment on every call, including direct calls to previously advertised tools. No positive authorization cache across requests. A session ID alone grants nothing.
4. Return HTTP 401 for invalid credentials, 403 for insufficient scope, session mismatch, attempted overrides or no assignment, and 503 when verification is unavailable. Stop before source access. Do not reveal configured tenants, roles or token contents.

Load policy and assignments together as one validated revision. Reject ambiguous assignments, unknown references and missing scope at startup. On reload, pause admissions, drain or cancel old work, then activate the new revision and invalidate old sessions. Acknowledge revocation only after old work can no longer release data or commit edits. A failed reload blocks shared traffic until a valid revision is active. For provider-side revocation, the next call after introspection reports inactivity must fail. In-flight calls already admitted may finish.

## Configuration contract

The example uses a single issuer. The service gets introspection credentials and database URLs from the operator environment. No secrets belong in YAML.

```yaml
security:
  dataset: sales-prod
  resource: https://onto.example.com/mcp
  issuer: https://identity.example.com
  introspection_endpoint: https://identity.example.com/introspect
  assignments:
    - { subject: alice, client_id: sales-bot, tenant: north, purpose: sales }
    - { subject: bob, client_id: sales-bot, tenant: south, purpose: sales }

objects:
  Customer:
    source: postgres://crm/public/customers
    key: id
    tenant_key: tenant_id
    properties: { id: {}, name: {}, email: { tags: [identifier] } }
  Order:
    source: postgres://crm/public/orders
    key: id
    tenant_key: tenant_id
    properties: { id: {}, customer_id: {}, amount: {} }
    links:
      customer: { to: Customer, via: customer_id }
  Totals:
    sql: SELECT customer_id, sum(amount) AS total FROM "order" GROUP BY customer_id
    key: customer_id
    properties: { customer_id: {}, total: {} }

purposes:
  sales:
    reads: [Order.*, Customer.id, Customer.name, Totals.*]

actions:
  CorrectAmount:
    on: Order
    set: [amount]
    rules: ["amount > 0"]
    purposes: [sales]
```

Every base object requires a text tenant column and a non-null tenant value for admission. Compare it exactly to the assigned tenant, without case folding or coercion. The tenant column is internal, excluded from properties, wildcard grants, links and action parameters. Reject a missing or incompatible column. Null and unknown tenants never match. Reject unscoped sources, including lookup tables. An object key is unique within its tenant. Fail ambiguous lookups and edits. A PostgreSQL key of `(tenant_id, id)` is valid here even though v0.2.0 discovery skips composite keys. Require manual mapping until discovery supports that shape.

For additional row permissions, a purpose may declare `filters: { Order: { owner_id: subject } }`. This means exact equality between a private, immutable text column and the verified subject. Combine it with the mandatory tenant predicate using AND. Reject unknown bindings and attempts to edit scope columns. Omitting the purpose filter leaves tenant scope, any source ACL and existing grants in force. Scope each object independently. A filter on orders does not restrict directly readable customers.

An optional `source_acl` names a separate private text column on a shared source.
Require a JSON array of strings containing the authenticated subject, with exact
case and no wildcard expansion. Combine this condition with every purpose’s
predicates. Reject missing or non-text columns and reject ACLs on derived objects
and tenant-wide materializations. Bind the raw ACL to approval fingerprints and
recheck both requester and reviewer access. See [source permissions](../shared-service.md#inherit-source-permissions).

## Enforcement order

1. Construct one immutable request context with request ID, issuer, subject, client, tenant, purpose, dataset and policy revision. Pass it through Cedar, MCP discovery, reads, actions and storage. Never use global mutable tenant state.
2. Restrict each source before it enters the private DataFusion session. Bind PostgreSQL predicate values as parameters in the read-only transaction. For files, apply typed filters at the scan boundary. Reject any provider that cannot enforce scope. Restrict first, then apply only matching edits. Never register raw tables in client SQL.
3. Build derived objects from those restricted inputs at every level, including cross-source joins. Preserve the existing independent field grants for derived output. Operators must review derived SQL and tag sensitive outputs. Apply public field masking after derivation. Preserve SQL NULLs, omitted fields in `get` and zero rows for fully hidden objects.
4. Resolve each link against its independently restricted target. Missing and out-of-scope targets look identical. For actions, check purpose, locate exactly one scoped row, validate the proposed values against that row and append within the same scope. An action grant never bypasses a row filter. Reject changes to keys and scope fields. Return the same missing-record response for foreign and nonexistent keys.
5. Apply current permissions to `tools/list`, `describe` and dispatch. Do not expose operator commands, private column names, raw database errors or hidden values through tool descriptions, rules or diagnostics. Keep result sets and row-bearing caches request-local. Timing and resource-contention side channels are outside this milestone.

## Storage, audit and transport

- Require a separate PostgreSQL edit store in shared mode. Use a dedicated scoped table. Every overlay lookup, append, index and history query includes dataset, tenant, object and key. Never merge legacy unscoped edits into shared reads. Leave local history untouched. Require explicit operator mapping before importing old edits. Never reuse a dataset ID for unrelated data or reuse a record key for a different entity.
- History stays operator-only and requires an explicit dataset and tenant. Return an opaque receipt for actions. Never expose the global edit sequence. Record request context, decision, operation, timestamp and outcome. For failed authentication record only verified fields and a request ID. Keep reasons and changed values in the restricted edit record. Log identifier access before releasing results. Fail closed on required audit failure and commit edit attribution atomically with the edit. Exclude tokens, credentials, raw SQL and row contents from operational logs and lineage. Optional lineage cannot replace required auditing.
- For both PostgreSQL sources and edit storage, require certificate chain and hostname verification on TCP connections, equivalent to [PostgreSQL verify-full](https://www.postgresql.org/docs/current/libpq-ssl.html). Support an operator CA bundle. Reject weaker modes, invalid certificates and plaintext fallback. Permit local Unix sockets. Preserve v0.2.0 local connection defaults outside shared mode. Retain separate source credentials, source privilege checks and read-only transactions.

## Release tests

Run against a real HTTP MCP client, a controllable authorization server, PostgreSQL with TLS and local files. Use the configuration above. Give both tenants customer `7` and order `42`. North has amount 100 and south has 900. Add south-only order `99` worth 50. Give each customer a distinct name and email.

| Exercise | Required result |
|---|---|
| Alice and Bob interleave calls on one service | Alice sees one order totalling 100. Bob sees two totalling 950. Each sees only their own customer through a join, link and nested derived view. |
| Repeat with customers in CSV, JSON and Parquet | Same results. Counts, subqueries, outer joins and aggregates cannot reveal foreign rows. A link with only a foreign match is omitted. |
| Alice requests email with a reason, looks up 99 and edits 99 | Email remains hidden. Both operations on 99 match the missing-key behaviour. No edit is appended. |
| Alice corrects 42 to 125 and restarts the service | North total is 125, south remains 950. North history shows 100 → 125. South, another dataset and legacy history are unchanged. Source values remain 100 and 900. |
| Add another north agent and enable the owner filter | Only the owner can read or edit 42. Reassigning the owner or tenant through an action fails. |
| Forge context, replay another subject's session, use a wrong audience or expired token, disconnect introspection | No data, metadata or edit is returned. Verify the specified authentication errors and zero source calls. |
| Remove Alice's assignment while a read and an action are paused | Exercise drain and cancellation. After acknowledgement no old result or write appears. Old tool calls fail. Bob can reconnect and continue. |
| Remove a tenant column, use a null tenant, duplicate an assignment or break a reload | No unscoped fallback. Null rows are invisible. Invalid configurations cannot serve traffic. |
| Break required audit storage or present an untrusted, expired or wrong-host database certificate | No protected result or unaudited edit. Test both database paths and verify no downgrade. |
| Run the v0.2.0 release suite against a local project | Existing CLI, stdio, SQLite, PostgreSQL and file behaviour still pass. |

Block release on any cross-tenant result, edit, metadata leak or post-revocation access. Record the test revision and platform results. Concurrent same-record updates and retry safety remain separate gates before recommending shared production use.
