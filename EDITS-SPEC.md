# Onto v0.4.0 shared edit specification

**Draft for review · 21 December 2026 · Baseline v0.3.0**

Alice and Eve both read north order 42 at 100. Alice proposes 125 and Eve proposes 140. Only one correction can commit against that version. If Alice wins but loses the response, retrying her original request returns her receipt, even after a restart. Eve must read the order again before deciding whether 140 still makes sense. Bob's south order 42 stays at 900.

This proposal covers the reliable edits and accountability requirements of [Release 2](SPEC.md#release-2--deploy-a-shared-service). Keep the [v0.3.0 identity, isolation and revocation rules](SECURITY-SPEC.md). Everything below is proposed for shared HTTP MCP. Local CLI, stdio MCP, SQLite and local PostgreSQL projects keep their current contracts.

## What the client does

1. Call `get` for the exact base object and key. Keep its version with the record shown to the user.
2. Generate one random UUID for the intended correction. Save it with the complete action arguments before sending.
3. On timeout, disconnection or HTTP 503, retry the same arguments with the same UUID. Reauthenticate and initialize a new session if needed. Use bounded backoff. If the outcome remains unknown, stop and reconcile with an operator.
4. On conflict, discard the proposal's version, read again and reconsider the change. Obtain fresh confirmation where required. A new intent gets a new UUID. Never automatically substitute the latest version.

### Proposed MCP contract

Preserve the existing JSON text returned by `get`. Add the version to the MCP tool result's `_meta`, outside the record so it cannot collide with a property or appear in SQL. The example omits unrelated fields.

```json
{
  "content": [{"type": "text", "text": "{\"id\":42,\"amount\":100}"}],
  "_meta": {"onto/recordVersion": "5b39c63e-dafb-4d19-961a-e386d0704b78"}
}
```

Return a version only for a successful top-level lookup of a base record the caller can act on. Require the caller to be able to read its key. An identifier key still requires justification on the read. Omit versions on linked records, derived objects, SQL results and read-only lookups. Clients must preserve result metadata to edit. A version grants no access.

Advertise `expected_version` and `idempotency_key` as required string arguments on every shared action. Reject shared configurations that use either name as an action parameter or grant an action to a purpose that cannot read the target key even with justification. Keep the existing business parameters and reason.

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

Return the following object as MCP `structuredContent` and mirror it as JSON text in `content`. Keep JSON-RPC IDs specific to each call. The opaque receipt identifies the original committed edit. It does not certify the current value. Use `get` for the next edit.

```json
{"status": "recorded", "receipt": "7cb826c8-2e75-450e-a81c-b67090189c54"}
```

For a tool failure set `isError` to true and use the same two representations, for example `{"status":"conflict"}`. Never include the winning value, version, actor, reason, rule text or database diagnostics.

| Result | Meaning and recovery |
|---|---|
| `recorded` | The correction committed. An exact replay returns the identical result. |
| `conflict` | An authorized, uniquely resolved record has a different version. Read again. |
| `idempotency_mismatch` | This caller already committed different input with this key. Stop and reconcile. |
| `unavailable` | Missing, ambiguous or out-of-scope record, or rejected proposal. No edit. |
| HTTP 400 | Missing or malformed arguments, including invalid UUIDs. Fix the client. |
| HTTP 401 or 403 | Keep the existing authentication, session and authorization errors. No receipt. |
| HTTP 503 | Verification, storage or required audit unavailable. Treat the commit outcome as unknown. |

## What the server guarantees

**One version per record.** Identify the record by dataset, tenant, object and canonical record key. All actors, purposes and actions share that version. Use a random opaque UUID, including for a record with no edits. Every accepted action rotates it once, even for disjoint fields or a change back to a previous value. A replay or rejection never rotates it. Never expose edit sequence numbers.

A `get` must pair the displayed overlay and version from the same committed state. Reading an old amount and attaching a newer version would allow a silent overwrite. Use one consistent edit-store snapshot for both. Check visibility before creating any initial version. Concurrent first reads must converge on one initial version.

**One receipt per committed intent.** Enforce a PostgreSQL uniqueness constraint on dataset, tenant, issuer, subject, client ID, purpose and idempotency key. Compare the action name, target object, record key, expected version, complete proposed values and reason against the stored request. Compare parsed JSON with sorted object keys, preserving array order, scalar types and exact strings. Reject duplicate JSON keys. Never compare only the cast values or the resulting edit. Exclude transport IDs, bearer tokens, session, request ID and policy revision.

Only a committed edit consumes a key. Retain its binding and original result for the lifetime of the edit, across restarts and reloads. Keep the binding in restricted storage. Never silently expire it. A caller in another scope can use the same UUID independently.

**Authorization comes first.** Authenticate each attempt. Check current assignment, purpose, action grant, key access and scoped row visibility before revealing a conflict, mismatch or receipt. A revoked caller gets no replay. Preserve the v0.3.0 reload barrier. An exact authorized replay returns the original receipt before testing for a stale version or evaluating the proposal again, even after a later edit. It grants no access to past row contents.

### Commit boundary

The current shared path validates before opening the append transaction. Move the final decision inside the PostgreSQL transaction. The following is one implementation using a record table and the existing append-only log.

1. Resolve exactly one authorized source row under the tenant and owner predicates. Reject missing and ambiguous matches identically. Use the same key representation as the overlay.
2. In the edit database, serialize attempts for the scoped retry key, then lock the scoped record version in that order. A transaction-scoped advisory lock for the retry key and a unique record row locked with `FOR UPDATE` suffice. Keep the database uniqueness constraint as a backstop. Initialize missing version rows with conflict-safe insertion.
3. Check the committed retry binding. Return replay or mismatch if present. Otherwise compare the expected version against the locked version. Reject a stale request before evaluating business rules.
4. For a fresh matching version, load the latest overlay through the locked transaction, apply it to the scoped source row and validate the complete proposed record. Derive before and after values from that state. Never reuse a pre-lock overlay or acquire a second pooled edit connection while holding the first.
5. Append the edit, store the retry binding and receipt, rotate the version and append the audit decision in one transaction. Release success only after commit. For replays and rejections, persist the decision without changing the edit or its version. If auditing fails, roll back and return 503. If commit acknowledgement is lost, resolve by retrying the original intent.

Serialize only competing operations. Unrelated records must be able to progress. Do not hold locks across OAuth calls or response delivery.

**Boundary of the guarantee.** Versions cover Onto edits. Source databases and files are independently controlled. Recheck row visibility and validate against the source on each new attempt. An out-of-band source change alone does not rotate the version. Operators must keep source rows stable during corrections and never reuse record keys. This milestone provides no distributed source transaction, source write-back, multi-record atomic action, external payment execution or multi-instance deployment guarantee.

## Central audit and operator recovery

Extend the existing PostgreSQL `onto_audit` log. Give each attempt a fresh request ID and return it in the HTTP response header `Onto-Request-Id` when available. Record time, verified scope, actor and client, purpose, policy revision, operation, decision, outcome and evaluated identifier field names. For successful writes and replays include the original receipt. Keep one edit per committed intent and one audit decision per completed attempt. A disconnected client may never receive a committed result. Never label an uncertain commit as rejected.

Add the proposed operator command `onto audit <dataset> <tenant> <request-id-or-receipt>`. A receipt returns the original decision and all replays in that scope. A request ID returns its decision, including any receipt. Return an empty list for absent or foreign matches. Require explicit scope, use bound parameters and expose no audit tool over MCP. Authentication failures without a verified tenant remain restricted to database operators.

Allowlist output fields. Keep raw SQL, tokens, credentials, retry keys, arguments, reasons and row values out of audit output, operational logs and lineage. Keep sensitive before and after values and reasons in restricted edit storage. Preserve scoped operator `history` for investigating corrections, redact identifier fields and reasons by default, and omit retry payloads and internal IDs. Include the receipt on new history entries so an operator can start from a known record when the client lost its response. Preserve pre-upgrade audit records without inventing missing outcomes.

If the client lost both IDs and cannot replay, the operator can match the exact scoped retry binding in restricted storage using the saved request. A similar change in history alone is insufficient evidence. Resolve any in-flight transaction before concluding that an edit is absent.

## Upgrade from v0.3.0

Stop admissions, drain the old service and back up the edit database. Apply an atomic, repeatable schema upgrade before serving. Preserve every scoped edit, its order, attribution and overlay. Initialize versions lazily against existing history. Leave historical retries unbound. Never import legacy unscoped edits. Fail closed on incomplete migration.

Upgrade clients to preserve metadata and supply both arguments. Old shared write requests fail with HTTP 400. Never infer a version or generate a retry key for them. Keep existing shared read text compatible. Prevent old writers from running alongside the upgraded service. Rolling back after new edits requires reconciling those edits before restoring a backup.

## Release tests

Extend the [two-tenant fixture](SECURITY-SPEC.md#release-tests) in `tests/shared.py`. Give Eve north sales access alongside Alice. Add a second north order and a second editable field only for the independent-write and disjoint-field cases. Use separate HTTP sessions, real PostgreSQL and deterministic barriers or database locks. Assert stored edits, versions and audit rows as well as client results.

| Exercise | Required result |
|---|---|
| Race first reads, then pause a read while a correction commits | First versions agree. Every returned amount and version describe the same committed state. |
| Race Alice and Eve from 100 with distinct retry keys | One receipt, one conflict, one edit from 100, one rotation. The total matches the winner. Repeat with disjoint fields and different actions. |
| Hold north 42 locked while Bob edits south 42 and another north order changes | Both unrelated edits complete independently. No cross-tenant values or receipts. |
| Send identical requests simultaneously, drop the winning response, restart and retry after another edit | All successful responses carry the original receipt. Exactly one edit for that intent. Each replay has a distinct audit request ID. |
| Reorder JSON fields, then change only reason, amount, action, authorized target or expected version | Reordering replays. Each changed request yields mismatch. No new edit or rotation. |
| Change a value back, then submit the original version with a fresh key | Conflict. A fresh read and newly confirmed correction can succeed. |
| Revoke Alice during a race, then retry over old and fresh sessions. Change the owner filter separately | Drain before acknowledgement. No unauthorized replay, conflict details or new edit. Missing and foreign targets remain indistinguishable. |
| Fail after append but before audit, then restore storage and retry | No partial edit, consumed key or version change. One successful retry. An audit outage also blocks receipt replay and protected reads. |
| Inspect history and audit as an operator | Correlate the edit and replays. Verify redaction, tenant isolation and no global sequence. |
| Upgrade a populated v0.3.0 database twice and try an old client | Same totals and history. No duplicate state. Unversioned writes fail. Local projects still pass unchanged. |

Run the Rust and policy suites, local release suite with PostgreSQL, and updated shared suite. Retain all v0.3.0 TLS, authentication, file, isolation and reload checks. Record the tested revision and platforms. Block release on any silent overwrite, duplicate commit, unauthorized disclosure, unaudited success or unrecoverable retry.
