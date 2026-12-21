# Onto v0.5.0 human approval specification

**Draft for review · 21 December 2026 · Baseline v0.4.0**

Alice asks her sales agent to correct north order 42 from 10,000 to 60,000 cents. The agent previews the change and submits it. The order stays at 10,000 until Priya in finance reviews the exact change and approves it. If someone corrects the order while Priya is reading, her approval fails and the newer value stands.

This is the first milestone of [Release 3](SPEC.md#release-3--execute-approved-business-operations). It covers one human decision on one shared Onto edit. **Approval commits the edit in the same transaction.** There is no separate execution permission for the agent. The source stays unchanged. Sandbox refunds, provider calls and reconciliation belong to v0.6.0.

Keep the [identity and isolation contract](SECURITY-SPEC.md) and [shared edit guarantees](EDITS-SPEC.md). All new commands, tools and configuration below are proposals.

## Configure one approval rule

Merge the following excerpt into the [sales example](SECURITY-SPEC.md#configuration-contract). Append Priya to the existing assignments, add the finance purpose and replace the action definition. Retain the dataset, issuer, endpoints, other assignments and objects. This example uses an integer amount in USD cents.

```yaml
security:
  assignments:
    - { subject: alice, client_id: sales-bot, tenant: north, purpose: sales }
    - { subject: priya, client_id: review-cli, tenant: north, purpose: finance }

purposes:
  sales:
    reads: [Order.*, Customer.id, Customer.name, Totals.*]
  finance:
    reads: [Order.id, Order.amount]

actions:
  CorrectAmount:
    on: Order
    set: [amount]
    rules: ["amount > 0"]
    purposes: [sales]
    approval:
      when: "amount > 50000"
      purpose: finance
      expires_in_seconds: 86400
```

- Existing validation rules always run first. Evaluate `when` against the same typed proposed row as those rules. Exactly one boolean false permits an immediate edit. True requires review. NULL, evaluation errors and invalid proposals cannot produce an edit or a pending request. Use `"true"` for unconditional review.
- Require all three approval fields. Reject unknown purposes, nonpositive or fractional lifetimes, unknown columns, nonboolean expressions and unknown configuration fields at startup and reload. Use the existing read-only rule planner. Require deterministic expressions over the proposed row.
- For this milestone, restrict reviewed actions to keys and changed fields that both purposes can read without justification. Reject identifier-tagged keys or changed fields. Keep unrelated identifiers hidden. An approval grant permits review of this action only. It grants no independent right to submit it, query other records or override a failed rule.
- Review every action that can change the protected field. Another action can otherwise bypass the threshold. Reject overlapping write sets on the same object where one action has an approval block and the other has a different block or none.
- Reject approval configuration outside shared mode. Projects without an approval block retain their current submission and response contracts.

## Agent workflow

Call `get` for the editable record. Keep its version with the displayed values. For each authorized action with an approval block, advertise `preview_<Action>` alongside the existing `act_<Action>`. Mark preview read-only. Explain in discovery that submission can return `pending`. Keep the SQL predicate and reviewer assignments private.

### 1. Preview

```json
{
  "name": "preview_CorrectAmount",
  "arguments": {
    "key": "42",
    "amount": 60000,
    "reason": "Correct the invoice total",
    "expected_version": "5b39c63e-dafb-4d19-961a-e386d0704b78"
  }
}
```

```json
{
  "status": "preview",
  "before": {"amount": 10000},
  "after": {"amount": 60000},
  "requires_approval": true,
  "expires_in_seconds": 86400
}
```

Preview uses the same permissions, scoped lookup, version check, casts and validation as submission. Show only the affected fields in their typed form. Omit the lifetime for immediate edits. Use `conflict` for a stale version and `unavailable` for a failed rule or inaccessible target. Audit the attempt. Never reserve an idempotency key, create a request, rotate a version or change data. Preview is optional and cannot authorize submission.

### 2. Submit

Call `act_CorrectAmount` with the same arguments plus a fresh `idempotency_key`. Always evaluate the live rules, including for direct calls without a preview. Preserve the v0.4.0 `recorded` response for immediate edits. When review is required, return this successful tool result in both structured content and JSON text.

```json
{
  "status": "pending",
  "approval_id": "61b0d746-be46-400c-9cfc-9725daf59e21",
  "expires_at": "2026-12-22T09:00:00Z"
}
```

Tell the user that the change awaits review. Only `recorded` means success. A pending request creates no edit, holds no lock after submission and leaves the version, history and derived totals unchanged. Independent proposals may coexist against the same version.

### 3. Check the outcome

Advertise `approval_status` to submitters with a reviewable action. Call it with only `approval_id`. Require the original dataset, tenant, issuer, subject, client and purpose, current action permission and scoped row visibility. Return only the ID, status, expiry and, for `recorded`, the edit receipt. Use `unavailable` for unknown, foreign or inaccessible IDs. If the requester loses access, only a scoped operator can investigate the decision through audit history. Never disclose reviewer identity or comments to the agent.

| State | Meaning | Agent response |
|---|---|---|
| `pending` | Awaiting an eligible reviewer | Wait or check again later. |
| `recorded` | A reviewer approved and the edit committed | Keep the receipt. Read again for current values. |
| `rejected` | A reviewer declined | Stop. Do not submit a replacement automatically. |
| `expired` | The decision deadline passed | Read again and seek fresh confirmation. |
| `stale` | Record, source or policy changed | Read again and reconsider the proposal. |

Only `pending` can transition. An approval ID identifies an immutable proposal and grants no authority. Terminal states never reopen. A new intent requires a new key. Return these business states as successful status lookups. Preserve v0.4.0 error and authentication semantics for failed calls.

## Human review

Provide a reviewer CLI that works without a project checkout, shell on the service host or database credentials. The proposed commands use the public HTTPS service URL from `ONTO_SERVER` and read a short-lived reviewer bearer token from standard input. Use the controlling terminal for confirmation. Never accept tokens in arguments or write them to logs.

```sh
onto approvals list
onto approvals show <approval-id>
onto approvals approve <approval-id>
onto approvals reject <approval-id>
```

Expose these operations through authenticated HTTPS POST requests to `/approvals` on the same origin. The proxy must forward that path. Use a JSON body with `operation` (`list`, `show`, `approve` or `reject`) and, except for `list`, `approval_id`. Return a JSON array for lists and a single object for other operations. Use HTTP 401 for invalid credentials, 403 for missing review permission, 404 for unknown or inaccessible IDs and 503 for unavailable dependencies. Reject extra fields, including substitute values, subjects and purposes. Keep review operations out of the MCP tool set. Apply the same origin checks, request IDs, error redaction and mandatory auditing as shared MCP.

Require fresh introspection on every request, the configured resource audience, both `onto:use` and `onto:review` scopes, and an assignment to the configured review purpose in the same tenant. Never issue review credentials to MCP clients acting autonomously. The operator must restrict issuance of `onto:review` to the interactive human client and individual human identities. Exclude shared accounts and unattended flows. A terminal prompt alone cannot establish human identity.

**Compare issuer and subject for separation of duties.** Alice cannot decide her own request through another client, purpose or session. Apply this check to listing, inspection, decision and decision replay. Enforce the reviewer's own row filters independently of the requester's. A guessed ID must not reveal another tenant's request.

- `list` returns only eligible pending requests with ID, action, object, key and UTC deadline. Apply visibility before counting or listing. Omit expired and stale requests.
- `show` returns the immutable proposal, including requester, action, target, typed before and after values, reason and deadline. The review grant explicitly permits reading the submitted reason. Treat it as untrusted text, escape terminal controls and keep it out of general audit output. Show no unrelated row data or raw rules.
- `approve` and `reject` fetch and display that same proposal and require explicit confirmation of the decision and ID. Abort on EOF, missing terminal or cancellation. Decisions accept no edits. To change the proposal, reject it and request a new one.
- Return the terminal state and approval ID. Include the receipt only for `recorded`. Repeating the winning decision by the same reviewer returns the same result after current authorization checks. A competing or opposite decision returns `already_decided` without disclosing the winner. For a stale or expired pending request, return that state without writing an edit.

The operator's existing `history` and `audit` commands remain inspection-only. Neither grants approval authority.

## Persistence and concurrency

### Bind one immutable proposal

Use the shared PostgreSQL edit database. Generate an opaque UUID for each approval, separate from request IDs, edit receipts and retry keys. Store the original verified requester context, dataset, tenant, object, key, action, exact normalized arguments including reason, typed before and after values, expected version, policy generation, creation time and absolute expiry. Retain enough restricted source state to detect a changed base row, including private scope fields. Never store bearer tokens or source credentials.

Extend the [v0.4.0 retry namespace](EDITS-SPEC.md#what-the-server-guarantees) across immediate edits and pending submissions. A committed submission consumes the key even if the proposal later expires or is rejected. Enforce uniqueness across both paths, including pre-upgrade committed keys. Concurrent identical submissions create one proposal. Different input with the same scoped key returns `idempotency_mismatch`.

After current authorization, check the binding before version checks or routing. An identical submission retry always returns the original submission result, including the original ID and deadline for a queued request. Use `approval_status` for the current state. No retry extends the deadline or converts an earlier proposal into a direct edit when rules change.

### Decide once

1. Authenticate the reviewer and resolve current assignments. Recheck the requester's original subject and client against the current dataset, tenant, purpose and action grant. Resolve exactly one row under each party's current filters. Deny an ineligible reviewer without consuming the request. Do not hold database locks across OAuth calls or human input.
2. Serialize decisions on the approval ID. Use one consistent lock order with the existing retry and record locks. Recheck terminal state after waiting. For approval, read the latest overlay through the locked edit transaction. Compare the bound version, source row, policy generation, typed effect and current rules. Never apply a stale request even if a rule now permits immediate execution.
3. For either decision, check expiry using the database clock **after** lock waits, immediately before deciding. At or after the deadline the request is expired. Otherwise any changed binding makes it stale. A temporary verification, source or storage outage returns 503 and leaves the request retryable. Missing or newly inaccessible rows must not leak through status or review.
4. Approval appends exactly one edit attributed to the requester, records the reviewer separately, rotates the version once and stores the receipt, terminal decision and audit entries atomically. Rejection, expiry and staleness record a terminal decision without an edit or version change. Any required audit failure rolls back the entire transition.
5. On a lost decision response, retry the same decision and ID. Resolve from durable state. Never infer success from a matching amount. Two proposals against one version can produce at most one edit, including when an immediate correction races an approval.

An authorized submission is a durable request. Expiry of the agent's access token alone does not cancel it. The reviewer authorizes execution with a fresh token. Revoke the requester's assignment and reload policy to invalidate outstanding requests. Never impersonate the requester or replay a stored credential.

### Restarts and policy changes

The current service generates a revision UUID on each load. Keep it for per-attempt auditing. Persist a separate policy generation for pending work. Reuse it on an identical restart or reload. Change it when the loaded ontology or assignments change, including returning to an earlier configuration after an intervening revision. A conservative comparison of the exact configuration bytes is acceptable. Document that formatting changes can invalidate requests.

Invalidate pending requests from previous generations as part of activation, including those whose former submitters can no longer see them. Keep the existing drain barrier and failed-reload behavior. Block serving if the generation cannot be established. Resolve expiry and source or record staleness on access, including status, listing and decision. An already elapsed deadline takes precedence over a later policy change. Persist the terminal transition once, including its cause. Restarts cannot extend deadlines. Source changes outside Onto cannot participate in the edit transaction. Keep source rows stable during the final check and commit.

## Audit and upgrade

Extend `onto audit <dataset> <tenant> <id>` to accept an approval ID. Correlate submission, inspection, decision, replay and any edit by approval ID. Preserve distinct authenticated actors, clients, purposes, request IDs, revisions, timestamps, outcomes and the final receipt. Keep the encrypted transport and restricted storage requirements of v0.3.0. Omit arguments, reasons, values, retry keys, tokens and private columns from audit output. Record denied attempts without exposing another scope's IDs. Audit each list call once and each detail view separately. A decision retry adds an attempt without duplicating the terminal event. History continues to show committed edits only.

Drain the old service and back up the edit database. Upgrade transactionally and repeatably before accepting traffic. Preserve existing versions, overlays, receipts, retry bindings and audit history. Never infer approval from a historical edit. Upgrade agents to recognize `pending` before enabling an approval rule. Keep old writers offline. No background worker, web UI, multi-stage review or external provider is required.

## Release tests

Extend the shared HTTP fixture with a human reviewer client, a second eligible reviewer, overlapping north and south keys and independently filtered rows. Exercise the real CLI through a terminal and direct HTTP calls. Use database locks or barriers for races and controlled deadlines for expiry.

| Exercise | Required result |
|---|---|
| Preview 0, 50,000 and 50,001 cents, then submit directly without preview | Invalid, immediate and pending respectively. Preview changes only audit history. Direct submission enforces the same boundary. |
| Remove a reviewer purpose, overlap an unrestricted action, use a NULL predicate or enable approval locally | Invalid configuration fails closed. A runtime NULL never permits an immediate edit. |
| Queue 60,000 from 10,000 and approve | No change before review. Afterwards one edit, one rotation, one receipt and an updated derived total. The source remains 10,000. |
| List, inspect and decide as the submitter under a second client, an agent without review scope, a foreign reviewer or a filtered reviewer | No disclosure or decision. The legitimate reviewer can still act. |
| Race identical submissions, lose the response, restart and retry | One proposal and deadline. Changed input conflicts. A retry after rejection cannot reopen the request. |
| Race approval with rejection, two approvals, another proposal and an immediate edit | One terminal decision per request and at most one committed edit per starting version. Lost-response replay returns the original outcome. |
| Hold a lock across expiry, change the base row, change policy and revert it, or revoke an assignment during review | No late or stale edit. Identical restart preserves valid pending work. Failed reload blocks traffic. |
| Break audit storage before submission and before approval, then restore and retry | No unaudited proposal or edit. One durable result after recovery. Audit by approval ID reconstructs both actors without row contents. |
| Upgrade a populated v0.4.0 store twice and replay an old edit | Same receipt, version and history. Original CLI, stdio and shared suites still pass. |

For the milestone demo, submit seven eligible corrections on separate records. Five commit immediately. Review the remaining two, reject one and approve one. Drop the approval response and retry. Require exactly six edits, one rejection, seven traceable submissions and zero external calls. The [v0.6.0 provider milestone](SPEC.md#release-3--execute-approved-business-operations) repeats this scenario with sandbox refunds.
