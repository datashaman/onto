# Onto v0.19.0 — HTTP sources

**Draft for review · 22 December 2026**

An operator should be able to join orders from a REST API to a local customer list, let an agent see the buyer's name and correct an amount without giving the agent an HTTP client or a source credential.

The operator must be able to predict the cost of a read. With the defaults below, one operation can issue at most **10 source requests across the project**. A failed page invalidates the entire read. A partial total must never look like a complete answer.

## 1. Walkthrough

Use an empty local project and a disposable HTTPS service. The example host stands in for the operator's service. Configure a read-only bearer token in `SHOP_ACCESS_TOKEN` outside the project. Bind the alias to the exact endpoint in the environment so editing a project cannot redirect that token.

```sh
export SHOP_HTTP_URL=https://api.example.com/orders
onto init https://api.example.com/orders --alias shop --items data --cursor after next_cursor
onto test
onto author
```

The service returns these two responses, first for the configured URL and then for `/orders?after=p2`.

```json
{"data":[{"id":"001","buyer_id":"007","amount":120}],"next_cursor":"p2"}
```

```json
{"data":[{"id":"002","buyer_id":"007","amount":150}],"next_cursor":null}
```

1. Discovery reports two requests, two records and the verified text key `id`. Inspect the generated types. The initial purpose has no reads or actions. Denial cases pass with the network disconnected.
2. Create `customers.csv` with header `id,name,email` and row `007,Ana,ana@example.test`. In [Author](visual-ontology-authoring.md), add `customers` with key `id`, tag `email` as an identifier and link `orders.buyer` via `buyer_id` to customers.
3. Grant `local` only the three order fields, `customers.id` and `customers.name`. Review and download the YAML, stop Author, replace the project configuration and update the policy cases. Keep an explicit email denial.

```sh
onto test
onto doctor --connect
onto get local orders 001
onto query local 'SELECT SUM(amount) FROM orders'
onto serve --local
```

Order `001` shows Ana and the total is 270. Each connected CLI invocation reads two pages independently. To try caching, set `cache_seconds: 30` as shown below before starting the server. In the explorer, follow **buyer** and return through **Incoming**. With caching enabled, both directions can reuse one complete collection. Neither the email address nor the bearer token appears.

## 2. Configure one collection per alias

Reuse the [spreadsheet](spreadsheet-sources.md) property types, local-only validation and discovery output. The proposed object below shows the walkthrough with an optional 30-second cache. Discovery defaults to zero seconds.

```yaml
objects:
  orders:
    source: rest://shop
    http:
      auth: bearer
      items: data
      cursor: {param: after, next: next_cursor}
      cache_seconds: 30
    key: id
    properties:
      id: {type: text}
      buyer_id: {type: text}
      amount: {type: integer}
```

Here `rest://shop` is an alias reference only. Transport always requires HTTPS. Accept the existing database alias grammar and uppercase environment lookup. Reject paths, user information, ports, queries and fragments in the reference. Never send an alias reference to a URL loader. Reserve the `http` block for these objects and reject `format`, unknown options and conflicting definitions for the same alias. Reuse a single collection for multiple projections.

- Require `--alias NAME`. Before discovery, compare the supplied URL with `<ALIAS>_HTTP_URL` after the same strict parsing and require equality. Use the last path segment as the object name or accept `--object NAME`. Allow the existing `Object=key` override. Never put secrets in command arguments.
- `--auth bearer` is the default. Send `<ALIAS>_ACCESS_TOKEN` in the Authorization header. For `--auth api_key`, send `<ALIAS>_API_KEY` in `X-API-Key`. Require explicit `--auth none` for a public endpoint and send no credentials. Never fall back to another mode. Reject empty credentials and header control characters.
- Without `--items FIELD`, expect a top-level array. With it, expect an object with that exact top-level array member. No JSONPath, executable templates or nested flattening. Choose at most one pagination mode below. Show all resulting options in the generated YAML.
- Keep one alias bound to one collection and account. Repointing an alias can attach old corrections to unrelated records. Use a new project for a new identity space. Review changes to source, key, type, authentication and pagination in Author and policy diff.

## 3. Complete the collection within a budget

Fetch sequentially using GET. Start from the configured endpoint on every refresh. Pagination names are plain identifiers, and parameter values are encoded once by the URL builder. Cursor and next-link modes require an envelope and an explicit continuation member on every page.

| Discovery option | YAML under `http` | Next request and termination |
|---|---|---|
| Omitted | No pagination field | One response is the entire collection. Reject an advertised HTTP Link continuation. |
| `--cursor after next_cursor` | `cursor: {param: after, next: next_cursor}` | Send the nonempty string as `after`. Only JSON null ends the collection. |
| `--offset offset limit 100` | `offset: {param: offset, limit: limit, size: 100}` | Start at zero. Advance by the requested size until a short page, including an empty final page. Require a service that honors that size. Reject oversized pages. |
| `--next next after` | `next: {field: next, param: after}` | Accept a relative or absolute link with the same HTTPS origin and exact path, containing only one nonempty `after` value. Extract that value and rebuild the request from the trusted endpoint. Only JSON null ends the collection. |

Reject conflicting continuation signals, repeated cursors, duplicate query parameters, repeated pages, invalid shapes and any continuation beyond budget. A full final offset page still requires the terminating request. Never assume the budget boundary is the end of the collection. Operators must choose the correct mode and a stable upstream ordering. Independent requests cannot guarantee a consistent upstream snapshot.

Proposed hard limits per operation are 10 requests, 10,000 records and 16 MiB of response bodies in aggregate. Allow page sizes of 1–1,000. Count every attempted source request, including failures. Stream and bound bodies before parsing. Apply the existing service deadline and memory budget across fetching, decoding and materialization. Use a 15-second overall HTTP deadline for CLI operations and honor shorter caller deadlines. Cancel abandoned reads and discard incomplete work.

Share a completed fetch across objects, joins and derived plans within the operation. Never issue requests per row, relationship target or SQL expression. A SQL limit cannot justify stopping early. Current query planning can materialize unrelated objects. Count those reads too and show per-alias page, byte and record counts in connected doctor output. Do not promise lazy fetching.

## 4. Restrict destinations and handle failures

Treat project files, agent input and provider responses as untrusted. Only the operator environment selects the endpoint. Apply the same checks during discovery, doctor, reads and action validation.

- Accept an absolute HTTPS URL with a DNS hostname, port 443 and a fixed path. Reject IP literals, user information, query strings, fragments, ambiguous escapes and path traversal. No arbitrary headers, request bodies, ambient cookies, proxy environment settings or redirects.
- Resolve all address records before connecting. Reject any non-public destination, including IPv4-mapped IPv6, loopback, private, link-local and metadata addresses. Connect to a validated address without a second DNS lookup. Preserve the hostname for certificate verification. Recheck on each new connection. Follow the [OWASP SSRF prevention guidance](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html).
- Accept only 200 responses containing UTF-8 JSON with a JSON media type. Request identity encoding and reject unexpected content encodings. Fail on truncated bodies, invalid JSON or duplicate member names. Never treat an error as an empty collection.
- Do not retry automatically. For 429, pause new requests to that alias in the current process for the [Retry-After](https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.3) interval, or 60 seconds when absent or invalid. Report the remaining wait. A CLI restart loses this state. Report 401 and 403 with credential or scope guidance.
- Diagnostics may identify the alias, object, page number, status and corrective step. Keep endpoint URLs, continuation values, credentials, raw headers, response bodies and row values out of diagnostics, logs, generated files and browser configuration. Never forward agent SQL, keys, filters or justifications to the provider.

## 5. Discover and validate records

Inspect all pages within budget before writing project files. Require flat JSON objects and plain field names. Report unsupported fields and reasons without samples. Preserve text exactly, including leading zeroes, and distinguish null, empty text, false and zero. Use the [spreadsheet scalar rules](spreadsheet-sources.md#3-preserve-values-and-identity) for integer, real, boolean and text. Missing non-key members are null. Omit nested, incompatible, all-null and unsafe numeric fields during discovery. Reject such incompatible values in declared fields at runtime.

Prefer a verified `id`, then one unambiguous `*_id`, otherwise require an explicit verified key. Check every page for null, blank, duplicate or incompatible keys before applying edits. Reject empty discovery. A valid empty collection with an existing declaration returns zero records. On a nonempty collection, fail if a declared field disappears entirely. Ignore new upstream fields until reviewed. Never infer relationships from matching values.

Generate deterministic YAML, identifier suggestions, empty grants, no actions and denial tests. Preserve existing files on failure or rerun. Author can edit the alias, options, types, key, tags, links and grants offline. Author, plain doctor, test, explain, compare and diff must issue zero requests with all credentials unset. Connected doctor bypasses cache, checks the complete collection and reports cost without initializing an edit store.

## 6. Cache, correct and audit

Allow `cache_seconds` from 0 to 300. Zero disables reuse between operations. Cache only complete, validated source data in process memory. Start expiry at successful completion. Isolate entries by project revision, resolved endpoint, credential identity and collection settings. Never persist credentials or cache contents. Bound retained memory within the service budget and evict entries when needed. Coalesce simultaneous refreshes for the same entry. Never serve expired data after an error. Invalidate the entry on a failed forced refresh or an authorization failure.

Reapply current edits, permissions, identifier protection and audit checks on every cache hit. Never cache purpose-specific results. Action previews, confirmations and direct writes require fresh upstream validation even inside the TTL. A changed record invalidates a preview. If refresh fails, record no correction. An accepted correction must appear immediately even when the source cache is warm.

Support CLI, explorer, stdio and local HTTP MCP. Keep corrections and history in the existing SQLite or PostgreSQL edit store. Reject shared startup and mixed-project snapshot capture before network access or copying files. Defer persistent caches, source-change reconciliation for remote data, upstream writes, webhooks, GraphQL, automatic OAuth flows and custom request templates.

## Release gates

1. Run the walkthrough against a deterministic HTTPS fixture. Inspect requests and verify exactly two GETs per cold collection, zero on a warm read and no per-row traffic. Exercise all auth modes, repeated aliases, manual keys, offline export and no partial files.
2. Cover all pagination modes, an exact multiple of the offset size, missing continuation fields, loops, duplicate keys across pages, drift, malformed bodies and empty collections. Fail page two and verify no partial result or cache entry.
3. Test the production destination checks separately from the isolated fixture transport. Cover DNS changes, mixed public and private answers, redirects, invalid certificates and hostile next links. Verify no credentials reach another destination. Provide no production switch to disable these protections.
4. Prove request, byte, row, memory and time ceilings across multiple aliases. Test 401, 403, 429, 5xx, timeout, disconnect, concurrent refresh, expiry and cache isolation. Assert redaction and verify that rate-limited reads issue no further requests during the wait.
5. Join orders with CSV, Excel and PostgreSQL. Traverse both link directions by keyboard at desktop width and 390 CSS pixels and through MCP. Test denied email, justified access, masked joins, forged requests and audit records on cache hits.
6. Correct order `001` to 125 with both edit stores. Expect 275 in Onto and 270 upstream after restart. Change the upstream row between preview and confirmation and reject the stale proposal. Verify shared and snapshot rejection, run existing suites and smoke-test both packaged binaries.
