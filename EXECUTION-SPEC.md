# Onto v0.6.0 sandbox refund specification

A support agent investigates a duplicate charge. It proposes a refund of 60,000 USD cents. Finance reviews the charge, amount, currency and reason. Stripe accepts the refund but the connection drops. Onto says the outcome is uncertain. Finance reconciles the original request and finds one successful refund.

This completes the [Release 3 demo](SPEC.md#release-3--execute-approved-business-operations) using the [shared security](SECURITY-SPEC.md) and [human review](APPROVALS-SPEC.md) contracts. Limit this release to Stripe test charges in USD. No live keys, arbitrary endpoints, background workers, generic connectors or automatic compensating charges.

## Configure a sandbox

Use a separate shared project and edit database. Add these assignments to the existing security block, set the dataset to `refunds` and configure the OAuth issuer, MCP resource and introspection endpoint as in the shared example.

```yaml
security:
  dataset: refunds
  resource: https://onto.example.com/mcp
  issuer: https://identity.example.com
  introspection_endpoint: https://identity.example.com/introspect
  assignments:
    - { subject: alice, client_id: sales-bot, tenant: north, purpose: support }
    - { subject: priya, client_id: review-cli, tenant: north, purpose: finance }

objects:
  Charge:
    source: postgres://crm/public/charges
    key: id
    tenant_key: tenant_id
    properties: { id: {}, amount: {}, currency: {}, refunded: {} }

purposes:
  support:
    reads: [Charge.*]
  finance:
    reads: [Charge.*]

actions:
  Refund:
    on: Charge
    execute: stripe_test_refund
    set: [amount, currency]
    rules: ["amount > 0"]
    purposes: [support]
    approval:
      when: "amount > 50000"
      purpose: finance
      expires_in_seconds: 86400
```

The source key is the Stripe charge ID. Use text for the key and lowercase currency, signed integer cents for captured `amount` and cumulative `refunded`. Mirror Stripe's captured and refunded totals into this source. Mark each sandbox charge with trusted Stripe metadata `onto_dataset` and `onto_tenant` matching the verified scope. Only the operator may set these bindings. Keep one stable sandbox account per deployment. Never reuse charge IDs across tenants.

For this action `set` defines the proposed refund parameters. Rules see the requested amount in the typed proposed row. The source and edit overlay are never changed by a refund. Disallow other writers on this object and refuse historical overlays. Require shared mode, a finance approval block, and justification-free access to the key, amount, refunded balance and currency for each party. Reject invalid configuration at startup and reload. A stricter condition is allowed. Nothing can waive finance review above 50,000 cents.

Set `ONTO_STRIPE_TEST_KEY` in the service environment. Accept only Stripe test secret or restricted test keys. Use the fixed HTTPS origin `https://api.stripe.com`, certificate verification, bounded waits and no redirects. Never send caller headers, tokens, user text or destination overrides. Do not expose provider credentials or raw provider errors in MCP, CLI, SQL, audit or logs.

## Request and review

Read the scoped charge and its record version with `get`. Preview with the arguments below, omitting the retry key. Submit with both UUIDs.

```json
{
  "name": "act_Refund",
  "arguments": {
    "key": "ch_example",
    "amount": 60000,
    "currency": "usd",
    "reason": "Duplicate charge",
    "expected_version": "5b39c63e-dafb-4d19-961a-e386d0704b78",
    "idempotency_key": "db799370-62c8-47f7-bc3f-2d47fe65e86f"
  }
}
```

`preview_Refund` has no provider traffic. Require explicit usd, a positive JSON integer, a matching charge and an amount no larger than captured minus refunded. Reject ambiguous rows, inconsistent totals, fractions, numeric strings and invalid proposals. Preview shows source amounts, requested amounts and the review requirement. Recheck all rules at submission. Return `pending` for review or dispatch immediately. Use `approval_id` for every accepted intent, including immediate refunds.

Retain the existing single scoped retry namespace across edits, reviews and refunds. An identical retry of a reviewed submission returns the original pending result. An immediate retry returns its durable outcome. Neither sends another POST. Use `approval_status` for the current state under the original identity, client, tenant, dataset, purpose and row filters. Never substitute a new key after an uncertain response.

Finance uses `onto approvals list`, `show`, `approve` or `reject`. Require separate subjects, current grants and both row filters. The winning decision is final. Replays by a competing reviewer or an opposite decision return `already_decided`. Never send a refund for a denied, rejected, stale or expired proposal. A provider read can reveal a stale balance.

## Execution and recovery

1. Serialize against the record version. Persist the bound proposal, decision, server-generated provider retry key, time and audit before any external write. Reserve at most one unresolved execution per charge. Recheck the requester’s authorization, approval, row, version, configuration generation, rules, absolute deadline and destination before sending. A restart cannot renew authorization.
2. Read the [charge](https://docs.stripe.com/api/charges/object) and require an exact sandbox match for ID, metadata, paid and captured state, currency and both balances. Send only the bound charge, cents and an opaque operation marker to [create a refund](https://docs.stripe.com/api/refunds/create). Use the same server-generated key for every attempt. Stripe infers currency from the charge.
3. Accept only a matching refund object with the exact charge, marker, currency, amount and provider reference. Only `succeeded` becomes `refunded`. Persist the reference, receipt, version rotation and audit together. Refresh the source before submitting another refund. A failed or canceled provider refund is terminal. An ambiguous response, provider delay, disconnect, crash or failed final commit leaves a recoverable reservation. Never count it as success.
4. Use `onto approvals unsettled` to find outstanding executions. Use `onto approvals reconcile <id>` to inspect Stripe by stored reference or [list refunds for the charge](https://docs.stripe.com/api/refunds/list) and match the operation marker. Recheck access on every call. A known reference, ambiguous search or provider outage never permits a new create. Only a complete negative search and still valid authorization allow an explicit same-key retry within 23 hours of authorization. [Stripe may prune keys after 24 hours](https://docs.stripe.com/api/idempotent_requests). Outside the safe window or after a binding change, allow lookup only. Escalate unresolved cases to the sandbox operator. Never clear a reservation based solely on a timeout.
5. For `requires_action` only, finance can explicitly confirm `onto approvals cancel <id>`. Verify the reference and current provider state. Use a separate stable cancellation key. [Stripe cancellation](https://docs.stripe.com/api/refunds/cancel) cannot reverse a completed refund. Preserve the original decision and all attempts.

Reconciliation and cancellation use the same authenticated POST endpoint and terminal confirmation as review. Keep them out of agent tools. Expose `pending_reconciliation`, `requires_action`, `refunded`, `failed` and `canceled` as business outcomes. Audit by approval ID must correlate requester, reviewer, attempts, provider reference and receipt without exposing keys, amounts, reasons or private columns. Back up and drain before migration. No old writers or restores over unresolved requests. A PostgreSQL transaction cannot roll back a provider call.

## Operator recovery

A pending review has no provider transaction. Use `list` to find it. An unsettled execution has a durable authorization and may already have changed Stripe. Use `unsettled` even when the original client lost its response. Both lists apply the finance review filters before returning IDs.

| Outcome | Next step |
|---|---|
| `pending_reconciliation` | Inspect and reconcile the same ID. A provider reference, when present, forces lookup by that reference. |
| `requires_action` | Check the test payment method. Reconcile after customer action or explicitly cancel if the provider allows it. |
| `refunded` | Keep the receipt and provider reference, then refresh the charge mirror. |
| `failed`, `canceled`, `stale`, `rejected`, `expired` | Stop. A new intent requires a fresh read, confirmation and retry key. |

Do not change the sandbox account, restore a backup or edit the ledger to clear an outstanding refund. If the source disappears, a reviewer loses access, the lookup returns more than 100 results or the credentials stop working, investigate in the original Stripe sandbox. Restore access only where authorized. Configuration changes invalidate pending reviews and prevent resending older executions. Provider lookup still requires current access.

## Release gate

Run the existing suites plus a deterministic HTTPS Stripe fixture with a test-only credential. Verify discovery, invalid configuration, tenant isolation, independent filters, threshold and balance boundaries, replay, competing submissions, source changes, malformed and uncertain results, lost responses, restart, deadline, cancellation and audit failure. Exercise seven distinct eligible requests. Five execute immediately, one is rejected and one approved. Lose the approved response and reconcile. Require six distinct provider refunds, one rejection, seven traceable intents and zero overlay edits. Real sandbox smoke testing requires an operator-provisioned test account and matching fixture charges.
